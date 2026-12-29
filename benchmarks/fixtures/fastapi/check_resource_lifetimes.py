"""Check static resource declarations against the locked FastAPI scope and cache rules."""

import asyncio
import json
from pathlib import Path
import sys
import tempfile
import unittest

from check_dependency_cache import call_table, compare_cache_keys
from check_route_graph import run_inspector, write
from check_service_product import service_fixture
from dependency_cache import compile_dependency_cache
from dependency_graph import compile_dependency_graph
from model_schema import DeclarationError
from oracle import asgi_response
from resource_lifetimes import compile_resource_plan
from route_graph import service_analyzer
from service_ir import compiler_input


FIXTURE = {
    "facility/lifecycle.py": """\
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager as managed
from fastapi import Depends, FastAPI, HTTPException

events: list[str] = []

@managed
async def initialize(app: FastAPI):
    events.append("app.enter")
    try:
        yield
    finally:
        events.append("app.exit")

async def outer() -> AsyncIterator[int]:
    events.append("outer.enter")
    try:
        yield 7
    finally:
        events.append("outer.exit")

async def inner(seed: int = Depends(outer)) -> AsyncIterator[int]:
    events.append("inner.enter")
    try:
        yield seed + 1
    finally:
        events.append("inner.exit")

async def refuses(seed: int = Depends(outer)) -> AsyncIterator[int]:
    events.append("refuses.enter")
    if seed:
        raise HTTPException(409, "no resource")
    yield seed
""",
    "facility/routes.py": """\
from fastapi import Depends, FastAPI, HTTPException
from .lifecycle import events, initialize as setup, inner as scoped, outer, refuses

app = FastAPI(lifespan=setup, openapi_url=None)

@app.get("/probe")
async def probe(
    amount: int,
    first: int = Depends(scoped, scope="function"),
    repeated: int = Depends(scoped, scope="function"),
    fresh: int = Depends(scoped, scope="function", use_cache=False),
    independent: int = Depends(scoped, scope="request"),
) -> int:
    events.append("handler")
    return amount + first + repeated + fresh + independent

@app.get("/raises")
async def raises(token: int = Depends(scoped, scope="function")) -> int:
    events.append("throws")
    raise HTTPException(409, "handler failed")

@app.get("/partial")
async def partial(first: int = Depends(scoped, scope="function"), last: int = Depends(refuses)) -> int:
    events.append("should not execute")
    return first + last
""",
}


def native_function_fixture(app):
    _, project = service_fixture(app, """\
from fastapi import Depends, FastAPI, HTTPException
from resources import events, inner, refuses, failing_cleanup

app = FastAPI(openapi_url=None)

@app.get("/probe")
async def probe(
    n: int,
    first: int = Depends(inner, scope="function"),
    repeated: int = Depends(inner, scope="function"),
    fresh: int = Depends(inner, scope="function", use_cache=False),
) -> int:
    events.append(100)
    return n + first + repeated + fresh

@app.get("/partial")
async def partial(first: int = Depends(inner, scope="function"), last: int = Depends(refuses, scope="function")) -> int:
    return first + last

@app.get("/raised")
async def raised(first: int = Depends(inner, scope="function")) -> int:
    raise HTTPException(409, "endpoint failed")

@app.get("/exit-error")
async def exit_error(first: int = Depends(inner, scope="function"),
                     last: int = Depends(failing_cleanup, scope="function")) -> int:
    return first + last

@app.get("/events/count")
async def count() -> int:
    return len(events)

@app.get("/events/{index}")
async def event(index: int) -> int:
    return events[index]
""")
    (app / "resources.py").write_text("""\
from typing import AsyncIterator
from fastapi import Depends, HTTPException

events: list[int] = []

async def outer() -> AsyncIterator[int]:
    events.append(1)
    try:
        yield 7
    finally:
        events.append(10)

async def inner(seed: int = Depends(outer, scope="function")) -> AsyncIterator[int]:
    events.append(2)
    value = seed + 1
    try:
        yield value
    finally:
        events.append(20)

async def refuses() -> AsyncIterator[int]:
    events.append(3)
    if len(events) > 0:
        raise HTTPException(409, "acquisition failed")
    yield 0

async def failing_cleanup() -> AsyncIterator[int]:
    events.append(4)
    try:
        yield 1
    finally:
        events.append(40)
        raise HTTPException(409, "cleanup failed")
""", encoding="utf-8")
    return project


class ResourceTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        write(self.root, FIXTURE)

    def plan(self):
        analyzer, graph = service_analyzer(self.root, "facility.routes", "app")
        return compile_resource_plan(graph, analyzer)

    def test_multi_module_lifespan_and_scoped_cache(self):
        plan = self.plan()
        self.assertEqual(plan.application.target.name, "facility.lifecycle:initialize")
        self.assertEqual(plan.application.yield_at.file, "facility/lifecycle.py")
        probe = plan.routes[0]
        self.assertEqual([use.cache_slot for use in probe.acquire], [0, 1, 0, 1, 0, 1, 0, 2])
        self.assertEqual([use.path for use in probe.acquire if not use.use_cache], [(2,)])
        self.assertEqual(probe.before_response_start, ((2,), (1,), (0,)))
        self.assertEqual(probe.after_final_body_handoff, ((3,), (3, 0), (2, 0), (1, 0), (0, 0)))
        result = run_inspector(self.root, "facility.routes:app", emit="resources")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["resources"]["routes"][0]["before_response_start"],
                         [[2], [1], [0]])

    def test_rejects_dynamic_or_unmatched_resource_forms(self):
        source = FIXTURE["facility/lifecycle.py"]
        for modified, diagnostic in (
            (source.replace("yield seed + 1", "yield seed + 1\n        yield seed"),
             r"facility/lifecycle\.py:\d+:\d+: resource function requires one yield"),
            (source.replace("Depends(outer))", 'Depends(outer, scope="function"))', 1),
             r"facility/lifecycle\.py:\d+:\d+: request-scoped yield dependency cannot depend on function scope"),
            (source.replace("try:\n        yield 7", "try:\n        print('in protected acquisition')\n        yield 7"),
             r"facility/lifecycle\.py:\d+:\d+: resource cleanup requires a single yield"),
        ):
            with self.subTest(diagnostic=diagnostic):
                write(self.root, {"facility/lifecycle.py": modified})
                with self.assertRaisesRegex(DeclarationError, diagnostic):
                    self.plan()

    def test_native_handoff_rejects_lifetimes_without_execution_support(self):
        analyzer, graph = service_analyzer(self.root, "facility.routes", "app")
        with self.assertRaisesRegex(DeclarationError, "Native request-scoped yield cleanup"):
            compiler_input(graph, analyzer)
        write(self.root, {
            "facility/routes.py": """\
from fastapi import FastAPI
from .lifecycle import initialize

app = FastAPI(lifespan=initialize)

@app.get("/")
async def ok() -> int:
    return 1
""",
            "facility/lifecycle.py": FIXTURE["facility/lifecycle.py"].replace(
                'events.append("app.enter")', "app.state.ready = True"
            ),
        })
        analyzer, graph = service_analyzer(self.root, "facility.routes", "app")
        with self.assertRaisesRegex(DeclarationError, "Native lifespan requires a statically declared application state member"):
            compiler_input(graph, analyzer)


async def compare_reference(root):
    from importlib import import_module

    sys.path.insert(0, str(root))
    try:
        app = import_module("facility.routes").app
        events = import_module("facility.lifecycle").events
    finally:
        sys.path.pop(0)

    analyzer, graph = service_analyzer(root, "facility.routes", "app")
    for route in graph.routes:
        cache = compile_dependency_cache(compile_dependency_graph(route, analyzer, plan_resources=True))
        _, reference = call_table(app, route)
        compare_cache_keys(cache, reference)

    async def trace(scope, receive, send):
        async def traced_send(message):
            if message["type"] == "http.response.start":
                events.append("response.start")
            await send(message)
            if message["type"] == "http.response.body" and not message.get("more_body", False):
                events.append("body.handoff")

        await app(scope, receive, traced_send)

    async with app.router.lifespan_context(app):
        assert events == ["app.enter"], events
        for path, status, expected in (
            ("/probe?amount=5", 200, [
                "outer.enter", "inner.enter", "inner.enter", "inner.enter", "handler",
                "inner.exit", "inner.exit", "response.start", "body.handoff", "inner.exit", "outer.exit",
            ]),
            ("/probe?amount=bad", 422, [
                "outer.enter", "inner.enter", "inner.enter", "inner.enter",
                "inner.exit", "inner.exit", "inner.exit", "outer.exit", "response.start", "body.handoff",
            ]),
            ("/raises", 409, [
                "outer.enter", "inner.enter", "throws", "inner.exit", "outer.exit", "response.start", "body.handoff",
            ]),
            ("/partial", 409, [
                "outer.enter", "inner.enter", "refuses.enter", "inner.exit", "outer.exit", "response.start", "body.handoff",
            ]),
        ):
            events.clear()
            response = await asgi_response(trace, "GET", path)
            assert response[0] == status and events == expected, (path, response, events, expected)
        events.clear()
    assert events == ["app.exit"], events
    print("Locked FastAPI scope/cache keys and 4 resource event traces matched")


if __name__ == "__main__":
    if sys.argv[1:] == ["--reference"]:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, FIXTURE)
            asyncio.run(compare_reference(root))
    else:
        unittest.main(verbosity=2)
