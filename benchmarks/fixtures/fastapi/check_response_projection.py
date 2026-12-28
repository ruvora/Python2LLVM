"""Check response plans and compare their HTTP output with pinned FastAPI."""

import argparse
import asyncio
from contextlib import contextmanager
import json
import math
from pathlib import Path
import random
import runpy
import struct
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

from check_model_schema import load_reference
from check_route_graph import FIXTURES, REPO, run_inspector, write
from json_body import TypedRecord
from model_schema import DeclarationError
from oracle import asgi_response, assert_wire_response
from response_projection import ObjectValue, UnsupportedResponse, compile_response_plan, json_float, render_response
from response_shapes import ListShape, ObjectShape
from route_graph import service_analyzer


APP = """\
from fastapi import FastAPI
from pydantic import BaseModel, ConfigDict, Field

app = FastAPI(openapi_url=None)

class Detail(BaseModel):
    label: str = Field(validation_alias="text", serialization_alias="caption")
    secret: str = Field(default="hidden", exclude=True)
    price: float

class View(BaseModel):
    node: Detail
    requested: list[Detail]
    count: int = Field(default=2, ge=1)
    memo: str | None = None

class Closed(BaseModel):
    model_config = ConfigDict(extra="forbid")
    flag: bool

@app.get("/view", response_model=View, status_code=201)
def view():
    return {"requested": [{"text": "한😀\\\\n\\\\t\\\\\\"\\\\\\\\", "price": 1e-5}],
            "node": {"text": "first", "price": 1e-7, "secret": "omit"}, "private": True}

@app.get("/annotation", response_model_by_alias=False)
def annotation() -> Detail:
    return Detail(text="original", price=1e-7)

@app.get("/disabled", response_model=None, response_model_by_alias=False)
def disabled() -> Detail:
    return Detail(text="raw", price=1e-5)

@app.get("/unfiltered", response_model=None)
def unfiltered() -> View:
    return {"unexpected": "preserved", "value": None}

@app.get("/variants/{identifier}")
def variants(identifier: int):
    if identifier == 0:
        return Detail(text="record", price=-0.0)
    return {"error": "missing", "identifier": identifier}

@app.get("/invalid/{kind}", response_model=View)
def invalid(kind: int):
    if kind == 0:
        return {"requested": []}
    if kind == 1:
        return {"node": {"text": [], "price": 1.0}, "requested": []}
    return {"node": {"text": "ok", "price": 1.0}, "requested": [], "count": 0}

@app.get("/extra", response_model=Closed)
def extra():
    return {"flag": True, "extra": 1}

@app.delete("/implicit", status_code=204)
def implicit() -> None:
    pass

@app.delete("/discard", response_model=None, status_code=204)
def discard():
    return {"ignored": True}

@app.get("/string")
def string():
    return "한😀\\u0000\\u001f\\t\\n\\r/\\\\\\""

@app.get("/list")
def list_response() -> list[Detail]:
    return [{"text": "negative", "price": -0.0}, {"text": "small", "price": 1e-6}]

@app.get("/coercion", response_model=View)
def coercion():
    return {"node": {"text": "data", "price": "4.5"}, "requested": [],
            "count": "3.0", "memo": None, "internal": "discard"}

@app.get("/slice")
def slice_list():
    return [1, 2][1:]

@app.get("/typed-write", response_model=list[str])
def typed_write():
    items = [1]
    items[0] = "changed"
    return items
"""

UNTYPED_MUTATION = """\
shared = [1]

@app.get("/item-write")
def item_write():
    items = [1]
    items[0] = "changed"
    return items

@app.get("/aliased-write")
def aliased_write():
    items = [1]
    alias = items
    alias[0] = "changed"
    return items

@app.get("/global-write")
def global_write():
    alias = shared
    alias[0] = "changed"
    return shared

@app.get("/loop-write")
def loop_write():
    items = [1]
    for index in [0, 1]:
        if index:
            return items
        items[0] = "changed"
"""
MUTATION_PATHS = ("/item-write", "/aliased-write", "/global-write", "/loop-write")


def frontend(root, source=APP):
    write(root, {"main.py": source})
    return service_analyzer(root, "main", "app")


def plan_for(frontend_result, method, target):
    analyzer, graph = frontend_result
    matched = graph.match(method, target)
    assert matched.status is None and matched.route is not None, target
    return compile_response_plan(matched.route, analyzer)


def native_slots(value, models):
    """Test adapter for values produced by the original Python endpoint."""
    if isinstance(value, dict):
        return ObjectValue(tuple(value), tuple(native_slots(item, models) for item in value.values()))
    if isinstance(value, list):
        return tuple(native_slots(item, models) for item in value)
    if hasattr(type(value), "model_fields"):
        symbol, = [model.symbol for model in models if model.symbol.name.rsplit(":", 1)[-1] == type(value).__name__]
        model = next(schema for schema in models if schema.symbol == symbol)
        return TypedRecord(symbol, tuple(native_slots(getattr(value, field.name), models) for field in model.fields))
    return value


class ResponseProjectionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.graph = frontend(self.root)

    def plan(self, target, method="GET"):
        return plan_for(self.graph, method, target)

    def render(self, target, value, edge=0):
        return render_response(self.plan(target), edge, native_slots(value, ()))

    def test_list_slice_retains_collection_shape(self):
        shape = self.plan("/slice").alternatives[0].shape
        self.assertIsInstance(shape, ListShape)
        self.assertEqual(shape.element.kind, "i64")
        self.assertEqual(self.render("/slice", [2]).body, b"[2]")

    def test_item_writes_invalidate_return_proofs_including_aliases(self):
        self.assertIsNone(self.plan("/typed-write").alternatives[0].shape)
        graph = frontend(self.root, APP + UNTYPED_MUTATION)
        for target in MUTATION_PATHS:
            with self.subTest(target=target), self.assertRaisesRegex(
                DeclarationError, r"main\.py:\d+:\d+: cannot resolve a static JSON return shape",
            ):
                plan_for(graph, "GET", target)

    def test_projection_and_json_profiles(self):
        raw = {"requested": [{"text": '한😀\n\t"\\', "price": 1e-5}],
               "node": {"text": "first", "price": 1e-7, "secret": "omit"}, "private": True}
        with patch("json.loads", side_effect=AssertionError("response must not reparse JSON")):
            response = self.render("/view", raw)
        self.assertEqual(response.status, 201)
        self.assertEqual(response.body, (
            '{"node":{"caption":"first","price":1e-7},'
            '"requested":[{"caption":"한😀\\n\\t\\"\\\\","price":0.00001}],"count":2,"memo":null}'
        ).encode())
        self.assertEqual(response.headers[0], (b"content-length", str(len(response.body)).encode()))

    def test_schema_selection_and_alias_flag(self):
        self.assertEqual(self.plan("/view").selection, "explicit")
        annotated = self.plan("/annotation")
        self.assertEqual(annotated.selection, "annotation")
        self.assertFalse(annotated.by_alias)
        disabled = self.plan("/disabled")
        self.assertEqual(disabled.selection, "disabled")
        self.assertIsNone(disabled.schema)
        record = TypedRecord(disabled.models[0].symbol, ("raw", "secret", 1e-5))
        self.assertEqual(render_response(disabled, 0, record).body, b'{"caption":"raw","price":1e-05}')

    def test_distinct_return_edges_from_source(self):
        plan = self.plan("/variants/3")
        model, error = plan.alternatives
        self.assertEqual(model.shape.declaration, plan.models[0].symbol)
        self.assertIsInstance(error.shape, ObjectShape)
        self.assertLess(model.source.line, error.source.line)
        self.assertEqual([name for name, _ in error.shape.fields], ["error", "identifier"])
        error_value = ObjectValue(("error", "identifier"), ("missing", 3))
        self.assertEqual(render_response(plan, 1, error_value).body, b'{"error":"missing","identifier":3}')
        with self.assertRaises(UnsupportedResponse):
            render_response(plan, 0, error_value)
        with self.assertRaises(UnsupportedResponse):
            render_response(plan, -1, error_value)

    def test_failed_validation_does_not_publish_success(self):
        for raw in (
            {"requested": []},
            {"node": {"text": [], "price": 1.0}, "requested": []},
            {"node": {"text": "ok", "price": 1.0}, "requested": [], "count": 0},
        ):
            with self.subTest(raw=raw):
                result = self.render("/invalid/0", raw)
                self.assertEqual((result.status, result.body), (500, b"Internal Server Error"))
                self.assertIn((b"content-type", b"text/plain; charset=utf-8"), result.headers)
        self.assertEqual(self.render("/extra", {"flag": True, "extra": 1}).status, 500)

    def test_empty_body(self):
        plan = self.plan("/implicit", "DELETE")
        self.assertTrue(plan.alternatives[0].implicit)
        for plan, payload in ((plan, None), (self.plan("/discard", "DELETE"), ObjectValue(("ignored",), (True,)))):
            result = render_response(plan, 0, payload)
            self.assertEqual((result.status, result.headers, result.body),
                             (204, ((b"content-type", b"application/json"),), b""))

    def test_source_schema_edits_and_inspector(self):
        graph = frontend(self.root, renamed_source())
        changed = plan_for(graph, "GET", "/view")
        value = ObjectValue(("entry", "node", "requested"), (
            7, ObjectValue(("text", "price"), ("edit", 1.0)), (),
        ))
        self.assertEqual(render_response(changed, 0, value).body,
                         b'{"entry":7,"node":{"title":"edit","price":1.0},"requested":[],"memo":null}')
        inspected = run_inspector(self.root, "main:app", emit="responses")
        self.assertEqual(inspected.returncode, 0, inspected.stderr)
        responses = json.loads(inspected.stdout)["responses"]
        self.assertEqual(responses[0]["plan"]["schema"]["declaration"]["name"], "main:PublicView")

    def test_unsupported_values_and_source(self):
        for value in (math.inf, math.nan):
            with self.assertRaises(UnsupportedResponse):
                json_float(value, pydantic_format=True)
        with self.assertRaises(UnsupportedResponse):
            self.render("/string", "\ud800")
        with self.assertRaises(UnsupportedResponse):
            self.render("/string", 1 << 64)
        graph = frontend(self.root, APP.replace('return {"error": "missing", "identifier": identifier}',
                                                 'return dict(error="missing")'))
        with self.assertRaisesRegex(DeclarationError, r"main\.py:\d+:\d+: cannot resolve a static JSON return shape"):
            plan_for(graph, "GET", "/variants/1")


def renamed_source():
    return (APP.replace("Detail", "PublicDetail").replace("View", "PublicView")
            .replace('serialization_alias="caption"', 'serialization_alias="title"')
            .replace("    count: int = Field(default=2, ge=1)\n", "")
            .replace("class PublicView(BaseModel):\n", "class PublicView(BaseModel):\n    entry: int = 7\n"))


async def compare_case(graph, app, method, target, body=b"", edge=0, failure=False):
    from fastapi import routing
    from fastapi.exceptions import ResponseValidationError

    plan = plan_for(graph, method, target)
    original = routing.serialize_response
    captured = []

    async def observe(**kwargs):
        captured.append(kwargs["response_content"])
        return await original(**kwargs)

    async def wrapped(scope, receive, send):
        try:
            await app(scope, receive, send)
        except ResponseValidationError:
            if not failure:
                raise

    headers = ((b"content-type", b"application/json"),) if body else ()
    with patch.object(routing, "serialize_response", observe):
        expected = await asgi_response(wrapped, method, target, body, headers)
    assert len(captured) == 1, (target, captured)
    assert (expected[0] == 500) == failure, (target, expected)
    compiled = render_response(plan, edge, native_slots(captured[0], plan.models))
    assert_wire_response(expected, compiled)


def run_cases(graph, app, cases):
    async def run():
        for method, path, body, edge, failure in cases:
            await compare_case(graph, app, method, path, body, edge, failure)
    asyncio.run(run())
    return len(cases)


def get(path, *, edge=0, failure=False):
    return "GET", path, b"", edge, failure


def request(method, path, body=b""):
    return method, path, body, 0, False


def compare_synthetic(root):
    graph = frontend(root)
    app = runpy.run_path(str(root / "main.py"))["app"]
    cases = (
        get("/view"), get("/annotation"), get("/disabled"), get("/unfiltered"), get("/variants/0"),
        get("/variants/4", edge=1), get("/invalid/0", failure=True), get("/invalid/1", edge=1, failure=True),
        get("/invalid/2", edge=2, failure=True), get("/extra", failure=True), get("/string"), get("/list"),
        get("/coercion"), request("DELETE", "/implicit"), request("DELETE", "/discard"),
        get("/slice"), get("/typed-write"),
    )
    total = run_cases(graph, app, cases)
    renamed = frontend(root, renamed_source())
    app = runpy.run_path(str(root / "main.py"))["app"]
    total += run_cases(renamed, app, (get("/view"), get("/annotation")))
    print(f"Response projection synthetic wire comparisons (including 500 and 204): {total}/{total} match.")
    mutated = frontend(root, APP + UNTYPED_MUTATION)
    app = runpy.run_path(str(root / "main.py"))["app"]
    for target in MUTATION_PATHS:
        status, _, body = asyncio.run(asgi_response(app, "GET", target))
        assert (status, body) == (200, b'["changed"]'), (target, status, body)
        with unittest.TestCase().assertRaisesRegex(DeclarationError, "cannot resolve a static JSON return shape"):
            plan_for(mutated, "GET", target)
    print(f"Untyped collection mutations rejected at the return site: {len(MUTATION_PATHS)}/{len(MUTATION_PATHS)}.")


@contextmanager
def flat_module_root(root, names):
    saved = {name: sys.modules.pop(name, None) for name in names}
    sys.path.insert(0, str(root.resolve()))
    try:
        yield
    finally:
        sys.path.pop(0)
        for name, module in saved.items():
            sys.modules.pop(name, None)
            if module is not None:
                sys.modules[name] = module


def compare_applications(external):
    root = REPO / "examples/inventory-service"
    graph = service_analyzer(root, "app", "create_app")
    package = types.ModuleType("_response_inventory_reference")
    package.__path__ = [str(root)]
    sys.modules[package.__name__] = package
    app = load_reference(root / "app.py", package.__name__ + ".app").create_app()
    inventory = run_cases(graph, app, (
        get("/stock/notebook"),
        request("POST", "/reservations", b'{"sku":"notebook","units":2}'),
        get("/stock/notebook"),
    ))

    root = FIXTURES / "a8a"
    graph = service_analyzer(root, "main", "create_catalog")
    with flat_module_root(root, ("models", "routes")):
        app = runpy.run_path(str(root / "main.py"))["create_catalog"]()
        card = "/api/v1/cards/projection"
        cards = run_cases(graph, app, (
            get("/api/v1/cards/summary"),
            request("POST", card, b'{"details":{"label":"new"},"count":2}'),
            get(card), request("PUT", card, b'{"details":{"label":"updated"}}'),
            request("DELETE", card), get("/api/v1/cards/summary"),
        ))

    totals = [f"A7-B {inventory}/{inventory}", f"A8-A {cards}/{cards}"]
    if external is not None:
        graph = service_analyzer(external, "main", "app")
        assert isinstance(plan_for(graph, "GET", "/products/").alternatives[0].shape, ListShape)
        with flat_module_root(external, ("models",)):
            app = runpy.run_path(str(external / "main.py"))["app"]
            products = run_cases(graph, app, (
                get("/"), get("/products/"), get("/products/1"), get("/products/998", edge=1),
                request("POST", "/products/", b'{"id":42,"name":"a","description":"b","price":0.00001,"quantity":3}'),
                get("/products/42"), get("/products/"),
            ))
        totals.append(f"A8-B {products}/{products}")
    print("Original application response wire comparisons: " + ", ".join(totals) + ".")


def compare_float_spellings():
    from pydantic import TypeAdapter

    adapter = TypeAdapter(float)
    generator = random.Random(527)
    numbers = [-0.0, 0.0, 1e-5, -2.35e-5, 1e-6, 1e-7, 1e15, 1e16, 1e21, sys.float_info.max, 5e-324]
    numbers.extend(struct.unpack("<d", generator.randbytes(8))[0] for _ in range(1024))
    finite = [number for number in numbers if math.isfinite(number)]
    for number in finite:
        actual = json_float(number, pydantic_format=True).encode("ascii")
        assert actual == adapter.dump_json(number), (number, actual)
    print(f"Pydantic finite binary64 JSON spellings: {len(finite)}/{len(finite)} match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ResponseProjectionTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        with tempfile.TemporaryDirectory() as directory:
            compare_synthetic(Path(directory))
        compare_applications(args.external)
        compare_float_spellings()
    return 0


if __name__ == "__main__":
    sys.exit(main())
