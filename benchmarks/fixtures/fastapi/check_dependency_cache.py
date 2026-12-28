"""Check request cache plans and compare their behavior with pinned FastAPI."""

import argparse
import asyncio
from dataclasses import replace
import inspect
import json
from pathlib import Path
import runpy
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

from check_model_schema import load_reference
from check_response_projection import flat_module_root
from check_route_graph import REPO, run_inspector, write
from dependency_cache import PreparedInputs, compile_dependency_cache, resolve_dependencies
from dependency_graph import compile_dependency_graph
from http_parameters import bind_http, compile_http_plan
from oracle import asgi_response
from route_graph import DeclarationError, service_analyzer
from validation_errors import ValidationIssue, render_validation_response


DEPENDENCIES = """\
from typing import Annotated
from fastapi import Depends, HTTPException, Request

def record(request: Request, label: str) -> None:
    trace = getattr(request.state, "trace", [])
    trace.append(label)
    request.state.trace = trace

async def counter(request: Request) -> int:
    record(request, "count")
    request.state.calls = getattr(request.state, "calls", 0) + 1
    return request.state.calls

def parent(request: Request, value: Annotated[int, Depends(counter, use_cache=False)]) -> int:
    record(request, "parent")
    return value

def sibling(request: Request, value: Annotated[int, Depends(counter)]) -> int:
    record(request, "sibling")
    return value

def nothing(request: Request) -> None:
    record(request, "none")
    return None

def required(request: Request, number: int) -> int:
    record(request, "required")
    return number

def blocked(request: Request, value: Annotated[int, Depends(required)]) -> int:
    record(request, "blocked")
    return value

def reject(request: Request):
    record(request, "reject")
    raise HTTPException(status_code=409, detail="dependency rejected")
"""
OTHER = """\
from fastapi import Request
from counters import record

def counter(request: Request) -> int:
    record(request, "other")
    request.state.calls = getattr(request.state, "calls", 0) + 1
    return request.state.calls
"""
MAIN = """\
from typing import Annotated
from fastapi import Depends, FastAPI, Request
from counters import counter, counter as alias, parent, sibling, nothing, required, blocked, reject
import other

app = FastAPI(openapi_url=None)

Cached = Annotated[int, Depends(counter)]
Bypass = Annotated[int, Depends(counter, use_cache=False)]

@app.get("/tt")
def tt(request: Request, x: Cached, y: Cached):
    return {"values": [x, y], "calls": request.state.calls}

@app.get("/tft")
def tft(request: Request, x: Cached, y: Bypass, z: Cached):
    return {"values": [x, y, z], "calls": request.state.calls}

@app.get("/ft")
def ft(request: Request, x: Bypass, y: Cached):
    return {"values": [x, y], "calls": request.state.calls}

@app.get("/fft")
def fft(request: Request, x: Bypass, y: Bypass, z: Cached):
    return {"values": [x, y, z], "calls": request.state.calls}

@app.get("/nested")
def nested(x: Annotated[int, Depends(parent)], y: Annotated[int, Depends(parent)],
           z: Annotated[int, Depends(sibling)]):
    return {"values": [x, y, z]}

@app.get("/symbols")
def symbols(x: Cached, y: Annotated[int, Depends(alias)], z: Annotated[int, Depends(other.counter)]):
    return {"values": [x, y, z]}

@app.get("/none", dependencies=[Depends(nothing, use_cache=False)])
def none(x: Annotated[None, Depends(nothing)], y: Annotated[None, Depends(nothing)]):
    return {"values": [x, y]}

@app.get("/invalid")
def invalid(x: Annotated[int, Depends(required, use_cache=False)], y: Annotated[int, Depends(blocked)],
            z: Cached):
    return {"values": [x, y, z]}

@app.get("/raised")
def raised(x: Cached, error: Annotated[int, Depends(reject)], later: Bypass):
    return {"values": [x, error, later]}
"""
ORDERS = {
    "/tt": ((1, 1), 1, ["fill", "hit"]),
    "/tft": ((1, 2, 1), 2, ["fill", "bypass", "hit"]),
    "/ft": ((1, 1), 1, ["fill", "hit"]),
    "/fft": ((1, 2, 1), 2, ["fill", "bypass", "hit"]),
}


def frontend(root, main=MAIN):
    write(root, {"main.py": main, "counters.py": DEPENDENCIES, "other.py": OTHER})
    return service_analyzer(root, "main", "app")


def plan_for(frontend_result, target):
    analyzer, graph = frontend_result
    match = graph.match("GET", target)
    assert match.status is None and match.route is not None, target
    return compile_dependency_cache(compile_dependency_graph(match.route, analyzer))


def values(result):
    return {name: holder.value for name, holder in result.arguments.items()}


async def count_results(plan, calls):
    async def invoke(signature, inputs):
        calls.append(signature.symbol)
        # Interleave solvers without sharing their request frames.
        await asyncio.sleep(0)
        return len(calls)

    return await resolve_dependencies(plan, lambda _: PreparedInputs({}), invoke)


class DependencyCacheTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.graph = frontend(self.root)

    def test_cache_argument_sequences_and_owners(self):
        for target, (expected, total, decisions) in ORDERS.items():
            with self.subTest(target=target):
                calls = []
                result = asyncio.run(count_results(plan_for(self.graph, target), calls))
                self.assertEqual(tuple(values(result).values()), expected)
                self.assertEqual(len(calls), total)
                self.assertEqual([item.outcome for item in result.decisions], decisions)
                self.assertIs(result.cache_owners[0], result.arguments["x"])
                self.assertIs(result.cache_owners[0], next(reversed(result.arguments.values())))
                if total == 2:
                    self.assertEqual(result.temporary_owners, (result.arguments["y"],))
                    self.assertIsNone(result.arguments["y"].slot)
                else:
                    self.assertEqual(result.temporary_owners, ())

    def test_actual_function_key_uses_symbol_and_profile(self):
        plan = plan_for(self.graph, "/symbols")
        self.assertEqual([use.slot for use in plan.uses], [0, 0, 1])
        self.assertEqual([item.key.target.name for item in plan.slots], ["counters:counter", "other:counter"])
        self.assertTrue(all(item.key.security_scopes == () and item.key.scope == "" for item in plan.slots))
        self.assertTrue(all(item.return_type.kind == "i64" for item in plan.slots))
        for invalid in (
            MAIN.replace("Depends(counter)]", 'Depends(counter, scope="function")]'),
            MAIN.replace("Depends, FastAPI", "Depends, FastAPI, Security").replace(
                "Depends(counter)]", 'Security(counter, scopes=["role"])]'),
        ):
            with self.subTest(source=invalid), self.assertRaises(DeclarationError):
                frontend(self.root, invalid)

    def test_child_side_effects_run_before_parent_hit(self):
        plan = plan_for(self.graph, "/nested")
        calls, count = [], 0

        async def invoke(signature, inputs):
            nonlocal count
            name = signature.symbol.name.rsplit(":", 1)[-1]
            calls.append(name)
            if name == "counter":
                count += 1
                return count
            return inputs["value"]

        result = asyncio.run(resolve_dependencies(plan, lambda _: PreparedInputs({}), invoke))
        self.assertEqual(calls, ["counter", "parent", "counter", "sibling"])
        self.assertEqual(values(result), {"x": 1, "y": 1, "z": 1})
        self.assertEqual([item.outcome for item in result.decisions], ["fill", "fill", "bypass", "hit", "hit", "fill"])
        self.assertIs(result.arguments["x"], result.arguments["y"])

    def test_cached_none_has_an_initialized_slot(self):
        plan = plan_for(self.graph, "/none")
        count = 0

        async def invoke(signature, inputs):
            nonlocal count
            count += 1
            return None

        result = asyncio.run(resolve_dependencies(plan, lambda _: PreparedInputs({}), invoke))
        self.assertEqual(count, 1)
        self.assertIsNotNone(result.cache_owners[0])
        self.assertEqual(values(result), {"x": None, "y": None})
        self.assertIs(result.arguments["x"], result.cache_owners[0])
        self.assertIs(result.arguments["y"], result.cache_owners[0])

    def test_validation_failure_skips_parent_and_does_not_fill_slot(self):
        plan = plan_for(self.graph, "/invalid")
        issue = ValidationIssue(("query", "number"), "missing", None)

        def prepare(signature):
            return PreparedInputs({}, (issue,) if signature.symbol.name.endswith(":required") else ())

        calls = []

        async def invoke(signature, inputs):
            calls.append(signature.symbol.name)
            return 9

        result = asyncio.run(resolve_dependencies(plan, prepare, invoke))
        self.assertEqual(calls, ["counters:counter"])
        self.assertEqual(result.issues, (issue, issue))
        self.assertEqual([decision.outcome for decision in result.decisions], ["invalid", "invalid", "invalid", "fill"])
        self.assertEqual(result.arguments, {})
        self.assertEqual(result.cache_owners, ())

    def test_validation_precedes_even_an_initialized_lookup(self):
        plan = plan_for(self.graph, "/tt")
        issue = ValidationIssue(("query", "number"), "missing", None)
        preparations, invocations = [], []

        def prepare(signature):
            preparations.append(signature.symbol)
            return PreparedInputs({}, () if len(preparations) == 1 else (issue,))

        async def invoke(signature, inputs):
            invocations.append(signature.symbol)
            return 1

        result = asyncio.run(resolve_dependencies(plan, prepare, invoke))
        self.assertEqual(len(preparations), 2)
        self.assertEqual(len(invocations), 1)
        self.assertEqual(result.issues, (issue,))
        self.assertEqual([item.outcome for item in result.decisions], ["fill", "invalid"])

    def test_interleaved_requests_have_independent_frames(self):
        plan = plan_for(self.graph, "/fft")

        async def run():
            return await asyncio.gather(*(count_results(plan, []) for _ in range(8)))

        results = asyncio.run(run())
        self.assertTrue(all(values(result) == {"x": 1, "y": 2, "z": 1} for result in results))
        self.assertEqual(len({id(result.cache_owners[0]) for result in results}), 8)

    def test_inspector_connects_occurrences_to_slots(self):
        command = run_inspector(self.root, "main:app", emit="dependencies")
        self.assertEqual(command.returncode, 0, command.stderr)
        route = next(item for item in json.loads(command.stdout)["dependencies"] if item["path"] == "/symbols")
        self.assertEqual([item["slot"] for item in route["cache"]["uses"]], [0, 0, 1])
        self.assertEqual(route["cache"]["slots"][0]["key"]["target"]["name"], "counters:counter")


def call_table(app, route):
    from fastapi.routing import APIRoute, iter_route_contexts

    context, = (ctx for ctx in iter_route_contexts(app.routes) if isinstance(ctx.original_route, APIRoute)
                and ctx.path == route.path and route.method in ctx.methods)
    reference = {}

    def visit(dependant, parent):
        for index, child in enumerate(dependant.dependencies):
            path = (*parent, index)
            reference[path] = child
            visit(child, path)

    visit(context.dependant, ())
    return context.endpoint, reference


def compare_cache_keys(plan, reference):
    from fastapi.dependencies.models import _get_cache_key

    identities = {}
    for use in plan.uses:
        original = reference[use.occurrence.path]
        key = _get_cache_key(dependant=original)
        actual = plan.slots[use.slot].key
        assert (actual.security_scopes, actual.scope) == key[1:]
        assert use.slot == identities.setdefault(key, len(identities)), (actual, key, use.slot)
    assert len(identities) == len(plan.slots)


async def compare_case(frontend_result, app, target):
    from fastapi import Request, routing
    from fastapi.exceptions import HTTPException

    analyzer, graph = frontend_result
    match = graph.match("GET", target)
    route = match.route
    plan = compile_dependency_cache(compile_dependency_graph(route, analyzer))
    endpoint, reference = call_table(app, route)
    compare_cache_keys(plan, reference)
    callables = {use.occurrence.target: reference[use.occurrence.path].call for use in plan.uses}
    query = target.partition("?")[2].encode("ascii")
    reference_state, request_state, endpoints = {}, {}, []
    request = Request({"type": "http", "app": app, "state": request_state, "query_string": query})
    path_names = tuple(match.parameters)
    signatures = {signature.symbol: signature for signature in plan.signatures}

    def prepare(signature):
        from_route = replace(route, parameters=tuple(item.parameter for item in signature.inputs))
        bound = bind_http(compile_http_plan(from_route, path_names), match.parameters, query, ())
        context = {item.parameter.name: request for item in signature.inputs if item.source == "context"}
        return PreparedInputs({**bound.values, **context}, bound.issues)

    async def call(function, inputs):
        result = function(**inputs)
        return await result if inspect.isawaitable(result) else result

    async def capture(scope, receive, send):
        scope["state"] = reference_state
        await app(scope, receive, send)

    original = routing.serialize_response

    async def capture_endpoint(**kwargs):
        endpoints.append(kwargs["response_content"])
        return await original(**kwargs)

    with patch.object(routing, "serialize_response", capture_endpoint):
        status, _, body = await asgi_response(capture, "GET", target)
    try:
        resolved = await resolve_dependencies(plan, prepare, lambda sig, args: call(callables[sig.symbol], args))
    except HTTPException as error:
        assert status == error.status_code and json.loads(body) == {"detail": error.detail}
        assert not endpoints
    else:
        if resolved.issues:
            assert status == 422 and body == render_validation_response(resolved.issues).body
            assert not endpoints and not resolved.cache_owners
        else:
            prepared = prepare(signatures[plan.endpoint])
            assert not prepared.issues
            projected = await call(endpoint, {**prepared.values, **values(resolved)})
            assert status == 200 and endpoints == [projected], (target, status, endpoints, projected)
    assert reference_state == request_state, (target, reference_state, request_state)


def compare_reference(root):
    analyzed = frontend(root)
    with flat_module_root(root, ("counters", "other")):
        app = runpy.run_path(str(root / "main.py"))["app"]
        paths = (*ORDERS, "/nested", "/symbols", "/none", "/invalid", "/raised", "/tt")
        for path in paths:
            asyncio.run(compare_case(analyzed, app, path))
    print(f"FastAPI request cache results, call traces and failures: {len(paths)}/{len(paths)} match.")

    root = REPO / "examples/inventory-service"
    package = types.ModuleType("_cache_inventory_reference")
    package.__path__ = [str(root)]
    sys.modules[package.__name__] = package
    inventory = load_reference(root / "app.py", package.__name__ + ".app").create_app()
    analyzed = service_analyzer(root, "app", "create_app")
    for path in ("/stock/notebook", "/stock/missing", "/stock/notebook"):
        asyncio.run(compare_case(analyzed, inventory, path))
    print("Original A7-B stock dependency calls and results: 3/3 match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(DependencyCacheTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        with tempfile.TemporaryDirectory() as directory:
            compare_reference(Path(directory))
    return 0


if __name__ == "__main__":
    sys.exit(main())
