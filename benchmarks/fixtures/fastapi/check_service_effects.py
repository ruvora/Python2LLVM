"""Verify service effect plans and observe ordering with pinned FastAPI."""

import argparse
import asyncio
from dataclasses import replace
import inspect
import json
from pathlib import Path
import sys
import tempfile
import types
import unittest

from check_model_schema import load_reference
from check_route_graph import FIXTURES, REPO, run_inspector, write
from check_service_state import install, plan_at
from dependency_cache import PreparedInputs
from http_parameters import bind_http, compile_http_plan
from oracle import asgi_response
from route_graph import service_analyzer
from service_effects import compile_execution_plan, execute_reference
from validation_errors import render_validation_response


SOURCE = """\
from asyncio import sleep as checkpoint
from typing import Annotated
from fastapi import Depends, FastAPI, HTTPException, Request

app = FastAPI(openapi_url=None)
app.state.stock = {"item": 5}
app.state.changes: list[str] = []

async def inner():
    await checkpoint(0)

async def outer():
    await inner()

async def immediate() -> int:
    return 1

def commit(stock: dict[str, int], count: int) -> None:
    stock["item"] = count - 1

@app.post("/unsafe")
async def unsafe(request: Request):
    stock = request.app.state.stock
    count = stock["item"]
    await outer()
    commit(stock, count)
    return {"value": count - 1}

@app.post("/immediate")
async def straight(request: Request):
    stock = request.app.state.stock
    count = stock["item"]
    first = await immediate()
    commit(stock, count)
    return {"value": count - first}

@app.post("/branch")
async def branch(request: Request, stop: bool):
    stock = request.app.state.stock
    count = stock["item"]
    if stop:
        await outer()
        return {"value": count}
    commit(stock, count)
    return {"value": count - 1}

@app.post("/before")
async def before(request: Request):
    await outer()
    request.app.state.changes.append("before")
    return {"ok": True}

@app.post("/after")
async def after(request: Request):
    request.app.state.changes.append("after")
    await outer()
    return {"ok": True}

async def gate(request: Request, number: int, reject: bool = False) -> int:
    request.state.gate = 1
    if reject:
        raise HTTPException(status_code=409, detail="rejected")
    return number

@app.get("/gate")
async def guarded(request: Request, value: Annotated[int, Depends(gate)]):
    request.state.endpoint = 1
    return {"value": value}

@app.get("/blocking")
def blocking():
    return open("unused").read()

@app.get("/dynamic")
async def dynamic():
    callback = outer
    await callback()
    return None
"""


def effect_at(root, module, entry):
    analyzer, graph = service_analyzer(root, module, entry)
    return compile_execution_plan(graph, analyzer), graph


def frontend(root):
    write(root, {"main.py": SOURCE})
    return effect_at(root, "main", "app")


def route_at(plan, path, method="POST"):
    route, = (route for route in plan.routes if route.path == path and route.method == method)
    return route


class ServiceEffectTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.plan, _ = frontend(self.root)

    def test_transitive_helper_write_and_suspension(self):
        functions = {summary.flow.symbol.name: summary for summary in self.plan.functions}
        self.assertTrue(functions["main:inner"].may_suspend)
        self.assertTrue(functions["main:outer"].may_suspend)
        self.assertFalse(functions["main:immediate"].may_suspend)
        self.assertEqual(functions["main:commit"].writes, functions["main:unsafe"].writes)
        self.assertTrue(functions["main:gate"].may_raise)
        unsafe = route_at(self.plan, "/unsafe")
        self.assertFalse(unsafe.uninterrupted_writes)
        self.assertIn("interrupted_write", {event.kind for event in unsafe.obligations})
        self.assertTrue(route_at(self.plan, "/immediate").uninterrupted_writes)
        self.assertTrue(route_at(self.plan, "/branch").uninterrupted_writes)
        self.assertEqual(len(route_at(self.plan, "/branch").suspensions), 1)

    def test_cancellation_plan_distinguishes_earlier_writes(self):
        before, after = (route_at(self.plan, path) for path in ("/before", "/after"))
        self.assertEqual(before.suspensions[0].possibly_committed, ())
        self.assertEqual(after.suspensions[0].possibly_committed, after.writes)
        self.assertTrue(before.uninterrupted_writes)
        self.assertTrue(after.uninterrupted_writes)

    def test_unproven_call_and_sync_diagnostics(self):
        blocking = route_at(self.plan, "/blocking", "GET")
        dynamic = route_at(self.plan, "/dynamic", "GET")
        self.assertTrue(any(event.description == "blocking call open" for event in blocking.obligations))
        self.assertTrue(any(event.kind == "unknown" for event in dynamic.obligations))
        self.assertEqual(blocking.serial_sync, ())

    def test_inventory_and_cards_effects(self):
        root = REPO / "examples/inventory-service"
        plan, _ = effect_at(root, "app", "create_app")
        reserve = route_at(plan, "/reservations")
        self.assertTrue(reserve.uninterrupted_writes)
        self.assertEqual(reserve.reads, reserve.writes)
        self.assertEqual(reserve.suspensions, ())
        stock = route_at(plan, "/stock/{sku}", "GET")
        self.assertEqual([symbol.name for symbol in stock.serial_sync], ["stock:get_stock"])
        plan, _ = effect_at(FIXTURES / "a8a", "main", "create_catalog")
        cards = "/api/v1/cards/{key}"
        for method in ("POST", "PUT", "DELETE"):
            route = route_at(plan, cards, method)
            self.assertEqual(len(route.writes), 1)
            self.assertIn("threaded_writer", {event.kind for event in route.obligations})
        self.assertEqual(len(route_at(plan, cards, "GET").reads), 1)

    def test_worker_boundary_between_dependency_read_and_endpoint_write(self):
        write(self.root, {"main.py": SOURCE + """
async def observe(request: Request) -> int:
    return request.app.state.stock["item"]

def neutral() -> int:
    return 1

@app.post("/worker")
async def worker(request: Request, count: Annotated[int, Depends(observe)],
                 delta: Annotated[int, Depends(neutral)]):
    request.app.state.stock["item"] = count - delta
"""})
        plan, _ = effect_at(self.root, "main", "app")
        route = route_at(plan, "/worker")
        self.assertFalse(route.uninterrupted_writes)
        self.assertIn("worker_enter", [site.kind for site in route.suspensions])
        self.assertIn("interrupted_write", [event.kind for event in route.obligations])

    def test_initializer_aliases_participate_in_sync_equivalence(self):
        write(self.root, {"main.py": SOURCE + """
seed = [1]
nested = [seed]

@app.get("/nested-sync")
def nested_sync():
    return nested

@app.post("/seed")
async def change_seed():
    seed.append(2)
"""})
        plan, _ = effect_at(self.root, "main", "app")
        route = route_at(plan, "/nested-sync", "GET")
        self.assertEqual([storage.name for storage in route.reads], ["main:nested"])
        self.assertEqual(route.serial_sync, ())
        self.assertIn("sync_equivalence", [event.kind for event in route.obligations])

    def test_inspection(self):
        command = run_inspector(self.root, "main:app", emit="effects")
        self.assertEqual(command.returncode, 0, command.stderr)
        effects = json.loads(command.stdout)["effects"]
        unsafe = next(route for route in effects["routes"] if route["path"] == "/unsafe")
        self.assertFalse(unsafe["uninterrupted_writes"])
        self.assertTrue(unsafe["suspensions"])


async def reservation_race(app):
    start = asyncio.Event()
    arrived = 0
    payload = b'{"sku":"notebook","units":2}'
    headers = ((b"content-type", b"application/json"),)

    async def enter(scope, receive, send):
        nonlocal arrived
        arrived += 1
        if arrived == 3:
            start.set()
        await start.wait()
        await app(scope, receive, send)

    replies = await asyncio.wait_for(
        asyncio.gather(*(asgi_response(enter, "POST", "/reservations", payload, headers) for _ in range(3))), 5,
    )
    statuses = sorted(status for status, _, _ in replies)
    remaining = sorted(json.loads(body)["remaining"] for status, _, body in replies if status == 201)
    return statuses, remaining, app.state.inventory.copy()


def compare_reservations():
    root = REPO / "examples/inventory-service"
    package = types.ModuleType("_effect_inventory_reference")
    package.__path__ = [str(root)]
    sys.modules[package.__name__] = package
    module = load_reference(root / "app.py", package.__name__ + ".app")
    reference, candidate = module.create_app(), module.create_app()
    plan, models = plan_at(root, "app", "create_app")
    install(plan, models, candidate, {})
    observed = asyncio.run(reservation_race(reference))
    planned = asyncio.run(reservation_race(candidate))
    assert observed == planned == ([201, 201, 409], [1, 3], {"notebook": 1}), (observed, planned)
    print("A7-B concurrent reference contract: 2 accepted, 1 conflict, final stock 1.")


async def compare_failure(plan, graph, reference, module, target):
    from fastapi import Request
    from fastapi.exceptions import HTTPException

    route = route_at(plan, "/gate", "GET")
    endpoint = graph.match("GET", target).route
    reference_state, planned_state = {}, {}
    query = target.partition("?")[2].encode("ascii")

    async def serve(scope, receive, send):
        scope["state"] = reference_state
        await reference.app(scope, receive, send)

    request = Request({"type": "http", "app": module.app, "state": planned_state})

    def prepare(signature):
        adjusted = replace(endpoint, parameters=tuple(item.parameter for item in signature.inputs))
        inputs = bind_http(compile_http_plan(adjusted, ()), {}, query, ())
        context = {item.parameter.name: request for item in signature.inputs if item.source == "context"}
        return PreparedInputs({**inputs.values, **context}, inputs.issues)

    async def invoke(signature, args):
        name = signature.symbol.name.split(":")[-1]
        value = getattr(module, name)(**args)
        return await value if inspect.isawaitable(value) else value

    status, _, body = await asgi_response(serve, "GET", target)
    try:
        result = await execute_reference(route, prepare, invoke)
    except HTTPException as error:
        assert status == 409 == error.status_code and json.loads(body) == {"detail": error.detail}
        assert planned_state == {"gate": 1}
    else:
        if result.issues:
            assert status == 422 and render_validation_response(result.issues).body == body
            assert planned_state == {}
        else:
            assert status == 200 and json.loads(body) == result.value == {"value": 3}
            assert planned_state == {"gate": 1, "endpoint": 1}
    assert planned_state == reference_state, (target, planned_state, reference_state)


async def cancellation_at(module, path):
    entered, pending = asyncio.Event(), asyncio.Event()
    trace = []
    request_scope = {}

    async def suspend(delay):
        assert delay == 0
        request_scope["fastapi_inner_astack"].callback(trace.append, "request-cleanup")
        request_scope["fastapi_function_astack"].callback(trace.append, "function-cleanup")
        trace.append("suspend")
        entered.set()
        try:
            await pending.wait()
        finally:
            trace.append("await-unwind")

    module.checkpoint = suspend

    async def serve(scope, receive, send):
        nonlocal request_scope
        request_scope = scope
        try:
            await module.app(scope, receive, send)
        finally:
            trace.append("request-exit")

    task = asyncio.create_task(asgi_response(serve, "POST", path))
    try:
        await asyncio.wait_for(entered.wait(), 5)
    finally:
        task.cancel()
        try:
            await task
        except asyncio.CancelledError:
            pass
    return trace, module.app.state.changes.copy()


def compare_checks(root):
    plan, graph = frontend(root)
    original = load_reference(root / "main.py", "_effects_failure_original")
    model = load_reference(root / "main.py", "_effects_failure_planned")
    for path in ("/gate?number=3", "/gate?number=bad", "/gate?number=3&reject=true"):
        asyncio.run(compare_failure(plan, graph, original, model, path))
    print("Reference dependency input failure, exception and endpoint gating: 3/3 match.")

    state, models = plan_at(root, "main", "app")
    for path, changes in (("/before", []), ("/after", ["after"])):
        original = load_reference(root / "main.py", "_effects_cancel_original")
        model = load_reference(root / "main.py", "_effects_cancel_planned")
        install(state, models, model.app, {})
        expected = asyncio.run(cancellation_at(original, path))
        actual = asyncio.run(cancellation_at(model, path))
        order = ["suspend", "await-unwind", "function-cleanup", "request-cleanup", "request-exit"]
        assert actual == expected == (order, changes), (path, actual, expected)
        actual_suspension, = route_at(plan, path).suspensions
        assert bool(actual_suspension.possibly_committed) == bool(changes)
    print("Reference cancellation and effects before unwind: 2/2 match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ServiceEffectTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        compare_reservations()
        with tempfile.TemporaryDirectory() as directory:
            compare_checks(Path(directory))
        if args.external is not None:
            plan, _ = effect_at(args.external, "main", "app")
            route = route_at(plan, "/products/")
            assert [slot.name for slot in route.writes] == ["main:products"]
            assert any(event.kind == "sync_equivalence" for event in route.obligations)
            assert len(route_at(plan, "/products/", "GET").reads) == 1
            print("Original A8-B shared list read and append effects verified.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
