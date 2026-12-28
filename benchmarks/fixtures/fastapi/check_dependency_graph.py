"""Compare static dependency occurrences with the pinned FastAPI request graph."""

import argparse
import asyncio
from dataclasses import replace
import json
from pathlib import Path
import runpy
import sys
import tempfile
import types
import unittest

from check_model_schema import load_reference
from check_response_projection import flat_module_root
from check_route_graph import FIXTURES, REPO, run_inspector, write
from dependency_graph import compile_dependency_graph
from model_schema import DeclarationError
from oracle import asgi_response
from route_graph import service_analyzer


DEPENDENCIES = """\
from typing import Annotated
from fastapi import Depends as Use, Request

def record(request: Request, name: str) -> None:
    trace = getattr(request.state, "trace", [])
    trace.append(name)
    request.state.trace = trace

def app_guard(request: Request):
    record(request, "app_guard")

def include_guard(request: Request):
    record(request, "include_guard")

def outer_guard(request: Request):
    record(request, "outer_guard")

def child_include_guard(request: Request):
    record(request, "child_include_guard")

def router_guard(request: Request):
    record(request, "router_guard")

def method_guard(request: Request):
    record(request, "method_guard")

def lookup(request: Request, sku: str) -> str:
    record(request, "lookup")
    return sku

Lookup = Annotated[str, Use(lookup, use_cache=False)]

async def transform(request: Request, item: Lookup) -> str:
    record(request, "transform")
    return item
"""
MAIN = """\
from typing import Annotated
from fastapi import APIRouter, Depends as Use, FastAPI, Request

import api_deps as calls
from api_deps import transform as actual_transform

inner = APIRouter(prefix="/inner", dependencies=[Use(calls.router_guard)])
outer = APIRouter(prefix="/outer", dependencies=[Use(calls.outer_guard)])

Wrapped = Annotated[str, Use(actual_transform, use_cache=False)]

@inner.get("/{sku}", dependencies=[Use(calls.method_guard)])
def fetch(request: Request, first: Wrapped, second: Wrapped):
    return {"trace": request.state.trace, "items": [first, second]}

outer.include_router(inner, dependencies=[Use(calls.child_include_guard)])
app = FastAPI(openapi_url=None, dependencies=[Use(calls.app_guard)])
app.include_router(outer, prefix="/api", dependencies=[Use(calls.include_guard)])
"""
TRACE = [
    "app_guard", "include_guard", "outer_guard", "child_include_guard", "router_guard", "method_guard",
    "lookup", "transform", "lookup", "transform",
]


def frontend(root, dependencies=DEPENDENCIES, main=MAIN):
    write(root, {"main.py": main, "api_deps.py": dependencies})
    return service_analyzer(root, "main", "app")


def one_graph(root):
    analyzer, graph = frontend(root)
    route, = graph.routes
    return compile_dependency_graph(route, analyzer)


class DependencyGraphTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_nested_order_call_symbols_and_occurrence_identity(self):
        plan = one_graph(self.root)
        self.assertEqual([item.target.name.split(":")[-1] for item in plan.occurrences], TRACE)
        self.assertEqual([item.argument for item in plan.occurrences], [None] * 6 + ["item", "first", "item", "second"])
        self.assertEqual([item.path for item in plan.occurrences], [
            (0,), (1,), (2,), (3,), (4,), (5,), (6, 0), (6,), (7, 0), (7,),
        ])
        self.assertEqual([item.use_cache for item in plan.occurrences], [True] * 6 + [False] * 4)
        self.assertEqual(plan.occurrences[-1].target, plan.occurrences[-3].target)
        self.assertEqual(plan.occurrences[-2].source.file, "api_deps.py")
        self.assertEqual(plan.occurrences[-1].source.file, "main.py")
        signatures = {signature.symbol.name: signature for signature in plan.signatures}
        leaf = signatures["api_deps:lookup"]
        self.assertFalse(leaf.asynchronous)
        self.assertEqual(leaf.return_type.kind, "str")
        self.assertEqual([(item.parameter.name, item.source) for item in leaf.inputs],
                         [("request", "context"), ("sku", "path")])
        self.assertTrue(signatures["api_deps:transform"].asynchronous)
        self.assertEqual(len(signatures), 9)

    def test_graph_tracks_renamed_source_and_route_specific_input(self):
        main = MAIN.replace("actual_transform", "renamed_alias").replace("/{sku}", "/fixed")
        analyzer, graph = frontend(self.root, DEPENDENCIES.replace("lookup", "read_code"), main)
        plan = compile_dependency_graph(graph.routes[0], analyzer)
        leaf, = (signature for signature in plan.signatures if signature.symbol.name == "api_deps:read_code")
        self.assertEqual(leaf.inputs[1].source, "query")
        self.assertEqual(plan.occurrences[-2].target, leaf.symbol)
        self.assertEqual(plan.occurrences[-2].argument, "item")

    def test_compiler_rejects_yield_dependencies_at_use_site(self):
        analyzer, graph = frontend(self.root, DEPENDENCIES.replace("    return sku", "    yield sku"))
        with self.assertRaisesRegex(DeclarationError, r"api_deps\.py:\d+:\d+: yield dependencies"):
            compile_dependency_graph(graph.routes[0], analyzer)

    def test_compiler_rejects_a_cyclic_resolved_graph(self):
        analyzer, graph = frontend(self.root)
        target, = (fn for fn in analyzer.functions.values() if fn.symbol.name == "api_deps:transform")
        original = target.parameters[1]
        recursive = replace(original, binding=replace(original.binding, target=target.symbol))
        analyzer.functions[target.symbol] = replace(target, parameters=(target.parameters[0], recursive))
        with self.assertRaisesRegex(DeclarationError, r"api_deps\.py:\d+:\d+: cyclic dependency:.*api_deps:transform"):
            compile_dependency_graph(graph.routes[0], analyzer)

    def test_inspection(self):
        plan = one_graph(self.root)
        command = run_inspector(self.root, "main:app", emit="dependencies")
        self.assertEqual(command.returncode, 0, command.stderr)
        inspected, = json.loads(command.stdout)["dependencies"]
        self.assertEqual(inspected["path"], "/api/outer/inner/{sku}")
        self.assertEqual(inspected["endpoint"]["name"], plan.endpoint.name)
        self.assertEqual(inspected["occurrences"][-2]["path"], [7, 0])


def reference_occurrences(dependant, parent=()):
    for index, child in enumerate(dependant.dependencies):
        path = (*parent, index)
        yield from reference_occurrences(child, path)
        yield path, child.call, child.name, child.use_cache


def assert_graphs(root, analyzed, app):
    from fastapi.routing import APIRoute, iter_route_contexts

    analyzer, graph = analyzed
    routes = [(method, context.path, context.dependant) for context in iter_route_contexts(app.routes)
              if isinstance(context.original_route, APIRoute) for method in sorted(context.methods)]
    count = 0
    for route, (method, path, reference) in zip(graph.routes, routes, strict=True):
        assert (route.method, route.path) == (method, path)
        native = compile_dependency_graph(route, analyzer)
        for actual, expected in zip(native.occurrences, reference_occurrences(reference), strict=True):
            path, target, argument, cache = expected
            source_file = Path(target.__code__.co_filename).resolve().relative_to(root.resolve()).as_posix()
            assert (actual.path, actual.target.source.file, actual.target.name.rsplit(":", 1)[-1],
                    actual.argument, actual.use_cache) == (path, source_file, target.__name__, argument, cache), (
                route.path, actual, expected,
            )
            count += 1
    return len(graph.routes), count


def compare_reference(root, external):
    analyzed = frontend(root)
    with flat_module_root(root, ("api_deps",)):
        app = runpy.run_path(str(root / "main.py"))["app"]
        routes, occurrences = assert_graphs(root, analyzed, app)
        assert (routes, occurrences) == (1, 10)
        status, _, body = asyncio.run(asgi_response(app, "GET", "/api/outer/inner/demo"))
        assert status == 200 and json.loads(body) == {"trace": TRACE, "items": ["demo", "demo"]}, (status, body)
    print("Nested FastAPI dependency graph and execution order: 10/10 occurrences match.")

    inventory_root = REPO / "examples/inventory-service"
    package = types.ModuleType("_dependency_inventory_reference")
    package.__path__ = [str(inventory_root)]
    sys.modules[package.__name__] = package
    inventory_app = load_reference(inventory_root / "app.py", package.__name__ + ".app").create_app()
    counts = [("A7-B", *assert_graphs(
        inventory_root, service_analyzer(inventory_root, "app", "create_app"), inventory_app,
    ))]

    cards = FIXTURES / "a8a"
    with flat_module_root(cards, ("models", "routes")):
        app = runpy.run_path(str(cards / "main.py"))["create_catalog"]()
        counts.append(("A8-A", *assert_graphs(cards, service_analyzer(cards, "main", "create_catalog"), app)))
    if external is not None:
        with flat_module_root(external, ("models",)):
            app = runpy.run_path(str(external / "main.py"))["app"]
            counts.append(("A8-B", *assert_graphs(external, service_analyzer(external, "main", "app"), app)))
    print("Original FastAPI dependency graphs: " +
          ", ".join(f"{name} {routes}/{routes} routes, {occurrences}/{occurrences} occurrences"
                    for name, routes, occurrences in counts) + ".")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(DependencyGraphTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        with tempfile.TemporaryDirectory() as directory:
            compare_reference(Path(directory), args.external)
    return 0


if __name__ == "__main__":
    sys.exit(main())
