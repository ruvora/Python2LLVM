"""Resolve bounded yield declarations and their cleanup obligations without executing Python."""

import ast
from dataclasses import dataclass

from dependency_cache import compile_dependency_cache
from dependency_graph import compile_dependency_graph
from model_schema import DeclarationError, Location, Symbol, TypeRef
from route_graph import yield_sites


@dataclass(frozen=True)
class ResourceDeclaration:
    target: Symbol
    value_type: TypeRef
    acquire: tuple[Location, ...]
    yield_at: Location
    cleanup: tuple[Location, ...]


@dataclass(frozen=True)
class Acquisition:
    path: tuple[int, ...]
    cache_slot: int
    target: Symbol
    scope: str
    use_cache: bool


@dataclass(frozen=True)
class RouteResources:
    endpoint: Symbol
    method: str
    path: str
    acquire: tuple[Acquisition, ...]
    # Order among potential acquisitions. A cache hit creates no cleanup
    # obligation, and each failure edge can unwind only initialized slots.
    before_response_start: tuple[tuple[int, ...], ...]
    after_final_body_handoff: tuple[tuple[int, ...], ...]


@dataclass(frozen=True)
class ResourceLifetimePlan:
    application: ResourceDeclaration | None
    declarations: tuple[ResourceDeclaration, ...]
    routes: tuple[RouteResources, ...]


def resource_body(function):
    node = function.node
    body = node.body
    # Boundaries refer to original Python statements and use their source positions.
    if ast.get_docstring(node, clean=False) is not None:
        body = body[1:]
    yields = tuple(yield_sites(node))
    if len(yields) != 1 or not isinstance(yields[0], ast.Yield):
        function.scope.fail(yields[1] if len(yields) > 1 else node, "resource function requires one yield")
    yielded = yields[0]
    acquire, end = body[:-1], body[-1]
    cleanup = ()
    if isinstance(end, ast.Try):
        if end.handlers or end.orelse or not end.finalbody or len(end.body) != 1:
            function.scope.fail(end, "resource cleanup requires a single yield protected by finally")
        cleanup, end = end.finalbody, end.body[0]
    if not isinstance(end, ast.Expr) or end.value is not yielded:
        function.scope.fail(yielded, "yield must end the acquisition block or appear alone in try/finally")
    return acquire, yielded, cleanup


def resource_declaration(function, value_type, *, lifespan=False):
    node = function.node
    acquire, yielded, cleanup = resource_body(function)
    if lifespan:
        params = function.parameters
        if (len(params) != 1 or params[0].kind not in {"positional-only", "positional-or-keyword"}
                or params[0].binding is not None or params[0].default is not None
                or node.args.vararg or node.args.kwarg):
            function.scope.fail(node, "lifespan requires one application parameter")
        if yielded.value is not None and not (
            isinstance(yielded.value, ast.Constant) and yielded.value.value is None
        ):
            function.scope.fail(yielded, "lifespan must yield None; declare shared state through the application")
    elif yielded.value is None and value_type.kind != "none":
        function.scope.fail(yielded, "yield dependency must provide its declared value")
    return ResourceDeclaration(
        function.symbol, value_type, tuple(map(function.scope.location, acquire)),
        function.scope.location(yielded), tuple(map(function.scope.location, cleanup)),
    )


def compile_resource_plan(graph, analyzer):
    app = analyzer.selected_app.lifespan
    application = None if app is None else resource_declaration(
        analyzer.functions[app], TypeRef("none"), lifespan=True,
    )
    declarations, routes = {}, []
    for route in graph.routes:
        dependencies = compile_dependency_graph(route, analyzer, plan_resources=True)
        cache = compile_dependency_cache(dependencies)
        acquisitions = []
        for use in cache.uses:
            occurrence = use.occurrence
            if not occurrence.scope:
                continue
            slot = cache.slots[use.slot]
            if occurrence.target not in declarations:
                declarations[occurrence.target] = resource_declaration(
                    analyzer.functions[occurrence.target], slot.return_type,
                )
            acquisitions.append(Acquisition(
                occurrence.path, use.slot, occurrence.target, occurrence.scope, occurrence.use_cache,
            ))
        routes.append(RouteResources(
            route.endpoint, route.method, route.path, tuple(acquisitions),
            tuple(use.path for use in reversed(acquisitions) if use.scope == "function"),
            tuple(use.path for use in reversed(acquisitions) if use.scope == "request"),
        ))
    return ResourceLifetimePlan(application, tuple(declarations.values()), tuple(routes))


def native_function_resources(graph, analyzer):
    if analyzer.selected_app.lifespan is not None:
        raise DeclarationError(analyzer.selected_app.lifespan.source, "Native lifespan execution is not available")
    if not any(any(yield_sites(function.node)) for function in analyzer.functions.values()):
        return {}
    plan = compile_resource_plan(graph, analyzer)
    supported = {}
    for route in plan.routes:
        for use in route.acquire:
            if use.scope != "function":
                raise DeclarationError(use.target.source, "Native request-scoped yield cleanup is not available")
    for declaration in plan.declarations:
        function = analyzer.functions[declaration.target]
        acquire, yielded, cleanup = resource_body(function)
        if not isinstance(function.node, ast.AsyncFunctionDef):
            function.scope.fail(function.node, "Native yield dependency requires an async function")
        if declaration.value_type.kind not in {"none", "bool", "i64", "f64"}:
            function.scope.fail(yielded, "Native yield must provide a scalar value")
        if yielded.value is not None and not isinstance(yielded.value, (ast.Constant, ast.Name)):
            function.scope.fail(yielded, "materialize the yielded value before the cleanup scope")
        for stmt in acquire:
            for node in ast.walk(stmt):
                if isinstance(node, ast.Return):
                    function.scope.fail(node, "Native acquisition cannot return before yielding")
        written = {node.id for stmt in acquire for node in ast.walk(stmt)
                   if isinstance(node, ast.Name) and isinstance(node.ctx, (ast.Store, ast.Del))}
        for stmt in cleanup:
            for node in ast.walk(stmt):
                if isinstance(node, ast.Name) and node.id in written:
                    function.scope.fail(node, "Native cleanup cannot yet capture acquisition locals")
                if isinstance(node, ast.Return):
                    function.scope.fail(node, "Native cleanup cannot return from the generator")
        supported[declaration.target] = declaration
    return supported
