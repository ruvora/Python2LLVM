"""Send the resolved service plan to the prebuilt Native compiler."""

import ast
from copy import copy
from dataclasses import asdict, replace

from dependency_graph import CallInput, CallSignature
from model_schema import Symbol, TypeRef
from request_ownership import compile_service_boundary
from resource_lifetimes import check_cleanup_bindings, native_yield_resources, resource_body, resource_declaration
from route_graph import Route, TypeHint
from service_effects import compile_execution_plan, ordered


def with_lifespan_entries(graph, analyzer):
    original = analyzer.selected_app.lifespan
    if original is None:
        return graph, analyzer, None
    function = analyzer.functions[original]
    empty_type = TypeRef("none")
    resource_declaration(function, empty_type, lifespan=True)
    acquire, yielded, cleanup = resource_body(function)
    check_cleanup_bindings(function, acquire, cleanup)
    argument = function.parameters[0].name
    for stmt in (*acquire, *cleanup):
        nodes = tuple(ast.walk(stmt))
        declared_reads = {
            node.value.value for node in nodes if isinstance(node, ast.Attribute)
            and isinstance(node.value, ast.Attribute) and node.value.attr == "state"
            and isinstance(node.value.value, ast.Name) and isinstance(node.ctx, ast.Load)
        }
        for node in nodes:
            if isinstance(node, ast.Name) and node.id == argument and node not in declared_reads:
                function.scope.fail(node, "Native lifespan requires a statically declared application state member")
    for stmt in acquire:
        for node in ast.walk(stmt):
            if isinstance(node, ast.Return):
                function.scope.fail(node, "Native lifespan cannot return before yielding")
    analyzer = copy(analyzer)
    analyzer.functions = analyzer.functions.copy()
    generated = []
    for label, statements in (("__lifespan_start", acquire), ("__lifespan_stop", cleanup)):
        symbol = Symbol(f"{function.scope.module}:{label}", function.symbol.source)
        node = copy(function.node)
        node.body = [*statements, ast.copy_location(ast.Return(value=None), yielded)]
        node.decorator_list = []
        node.args = ast.arguments(posonlyargs=[], args=[], vararg=None, kwonlyargs=[],
                                  kw_defaults=[], kwarg=None, defaults=[])
        analyzer.functions[symbol] = replace(function, node=node, symbol=symbol, parameters=(),
                                             returns=TypeHint("None", empty_type), async_context_manager=False,
                                             application_parameter=argument)
        generated.append(Route("GET", "/", symbol, True, (), (), None, "None", 204, original.source,
                               return_type=empty_type))
    lifespan = {
        "source": asdict(original), "start": asdict(generated[0].endpoint), "stop": asdict(generated[1].endpoint),
    }
    return replace(graph, routes=(*graph.routes, *generated)), analyzer, lifespan


def compiler_input(graph, analyzer, *, concurrency="preserve"):
    resources = native_yield_resources(graph, analyzer)
    graph, analyzer, lifespan = with_lifespan_entries(graph, analyzer)
    execution = compile_execution_plan(graph, analyzer, concurrency=concurrency, resources=resources)
    routes = []
    for route, effects in zip(graph.routes, execution.routes, strict=True):
        boundary = compile_service_boundary(route, analyzer)
        routes.append({
            "method": route.method,
            "path": route.path,
            "source": asdict(route.source),
            "boundary": asdict(boundary),
            "effects": asdict(effects),
        })
    targets = ordered({site.target for site in execution.state.calls if site.kind == "project"})
    helpers = []
    for target in targets:
        fn = analyzer.functions[target]
        helpers.append(CallSignature(
            target, isinstance(fn.node, ast.AsyncFunctionDef), fn.returns.type_ref if fn.returns else None,
            tuple(CallInput(param, "direct") for param in fn.parameters),
        ))
    result = {
        "version": 1,
        "entry": graph.entry,
        "concurrency": concurrency,
        "root_path": graph.root_path,
        "redirect_slashes": graph.redirect_slashes,
        "framework_routes": [asdict(route) for route in graph.framework_routes],
        "sources": analyzer.source_text,
        "models": [asdict(model) for model in graph.models],
        "state": asdict(execution.state),
        "functions": [asdict(function) for function in execution.functions],
        "routes": routes,
    }
    if analyzer.uses_disabled_dotenv:
        result["requires_disabled_dotenv"] = True
    if analyzer.compatibility is not None and analyzer.compatibility.facades:
        result["postgres_compatibility"] = True
        annotations = {}
        for fn in analyzer.functions.values():
            names = {arg.name for arg in fn.parameters}
            for node in ast.walk(fn.node):
                if (isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name)
                        and node.target.id not in names):
                    hint = analyzer.hint(node.annotation, fn.scope).type_ref
                    if hint.kind == "list" and hint.arguments[0].kind == "model":
                        source = fn.scope.location(node.annotation)
                        annotations[(source.file, source.line, source.column)] = {
                            "source": asdict(source), "type_ref": asdict(hint),
                        }
        result["local_annotations"] = list(annotations.values())
    if helpers:
        result["direct_helpers"] = [asdict(helper) for helper in helpers]
    if lifespan is not None:
        result["lifespan"] = lifespan
    if graph.middleware or graph.exception_handlers:
        result["middleware"] = {"layers": graph.middleware, "handlers": graph.exception_handlers}
    return result
