"""Send the resolved service plan to the prebuilt Native compiler."""

from dataclasses import asdict

from request_ownership import compile_service_boundary
from resource_lifetimes import native_function_resources
from service_effects import compile_execution_plan


def compiler_input(graph, analyzer, *, concurrency="preserve"):
    resources = native_function_resources(graph, analyzer)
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
    return {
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
