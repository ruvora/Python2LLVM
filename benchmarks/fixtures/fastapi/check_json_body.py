"""Verify JSON body plans against FastAPI and the existing V175 JSON backend."""

import argparse
import asyncio
import ctypes
import json
from pathlib import Path
import runpy
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

from check_model_schema import INVENTORY, load_reference
from check_route_graph import FIXTURES, analyze_routes, run_inspector, write
from http_parameters import UnsupportedParameterValue
from json_body import TypedRecord, UnsupportedJsonBody, bind_request
from oracle import asgi_response, assert_wire_response


JSON = ((b"content-type", b"application/json"),)
BODY_APP = """\
from typing import Annotated
from fastapi import Body, FastAPI
from pydantic import BaseModel, ConfigDict, Field

app = FastAPI(openapi_url=None)

LIMIT = Field(ge=10)

class Item(BaseModel):
    count: Annotated[int, LIMIT]

@app.post("/named-field")
def create(item: Item):
    return {"item": item.model_dump()}

class Part(BaseModel):
    code: str = Field(min_length=2)
    units: int = Field(ge=1)

class Envelope(BaseModel):
    model_config = ConfigDict(extra="forbid")
    part: Part = Field(validation_alias="piece")
    label: str | None
    flags: list[bool] = Field(default=[], max_length=3)
    price: float = Field(default=0.5, ge=0)
    children: list[Part | None] = []

@app.post("/ship/{batch}")
def ship(batch: int, payload: Envelope, trial: bool = False):
    return {"batch": batch, "payload": payload.model_dump(), "trial": trial}

@app.post("/embedded")
def embedded(item: Annotated[Part, Body(embed=True, alias="entity")],
             weights: Annotated[list[float], Body(alias="loads")] = []):
    return {"item": item.model_dump(), "weights": weights}

@app.post("/nullable")
def nullable(value: Annotated[Part | None, Body()] = None):
    return {"value": value.model_dump() if value is not None else None}

@app.post("/finite")
def finite(value: Annotated[float, Body(allow_inf_nan=False)]):
    return {"value": value}

@app.post("/strict")
def strict(value: int = Body(strict=True)):
    return {"value": value}

@app.post("/raw")
def raw(value: str = Body()):
    return {"value": value}
"""


def graph_at(root, source=BODY_APP):
    write(root, {"main.py": source})
    return analyze_routes(root, "main", "app")


def bind(graph, target, body, headers=JSON):
    match = graph.match("POST", target)
    assert match.route is not None and match.status is None, (target, match)
    route = match.route
    return bind_request(route.http_plan(), route.json_plan(graph.models), match.parameters,
                        target.partition("?")[2].encode("ascii"), headers, body)


def named_values(value, models):
    if isinstance(value, TypedRecord):
        return {field.name: named_values(item, models)
                for field, item in zip(models[value.model].fields, value.fields, strict=True)}
    if isinstance(value, tuple):
        return [named_values(item, models) for item in value]
    if isinstance(value, dict):
        return {name: named_values(item, models) for name, item in value.items()}
    return value


class JsonBodyTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.graph = graph_at(self.root)
        self.schemas = {model.symbol: model for model in self.graph.models}

    def test_named_field_metadata_retains_constraint_and_origin(self):
        item = next(model for model in self.graph.models if model.symbol.name == "main:Item")
        constraint, = item.fields[0].type_ref.constraints
        self.assertEqual((constraint.kind, constraint.value), ("ge", 10))
        self.assertEqual(BODY_APP.splitlines()[constraint.source.line - 1], "LIMIT = Field(ge=10)")
        result = bind(self.graph, "/named-field", b'{"count":1}')
        self.assertEqual(result.status, 422)
        self.assertEqual(result.issues[0].code, "greater_than_equal")
        write(self.root, {"limits.py": "from pydantic import Field\nMINIMUM = Field(ge=10)\n"})
        imported = graph_at(self.root, BODY_APP.replace(
            "LIMIT = Field(ge=10)", "from limits import MINIMUM as LIMIT",
        ))
        item = next(model for model in imported.models if model.symbol.name == "main:Item")
        self.assertEqual(item.fields[0].type_ref.constraints[0].source.file, "limits.py")
        self.assertEqual(bind(imported, "/named-field", b'{"count":1}').status, 422)

    def test_schema_symbols_slots_and_decoded_duplicate_keys(self):
        payload = br'{"piece":{"code":"xy","units":"3.0"},"pi\u0065ce":{"code":"AB","units":2},"label":null}'
        bound = bind(self.graph, "/ship/4?trial=yes", payload)
        self.assertIsNone(bound.status)
        record = bound.values["payload"]
        self.assertEqual(record.model.name, "main:Envelope")
        self.assertEqual(record.fields[0].model.name, "main:Part")
        self.assertEqual(named_values(bound.values, self.schemas), {
            "batch": 4, "trial": True,
            "payload": {"part": {"code": "AB", "units": 2}, "label": None, "flags": [], "price": 0.5, "children": []},
        })

    def test_error_order_and_no_partially_bound_arguments(self):
        raw = b'{"piece":{"code":"x","units":1.5},"flags":[{},2],"children":[{"code":"ok"},null],"extra":true}'
        bound = bind(self.graph, "/ship/no?trial=space", raw)
        self.assertEqual(bound.status, 422)
        self.assertEqual(bound.values, {})
        self.assertEqual([(issue.loc, issue.code) for issue in bound.issues], [
            (("path", "batch"), "int_parsing"), (("query", "trial"), "bool_parsing"),
            (("body", "piece", "code"), "string_too_short"), (("body", "piece", "units"), "int_from_float"),
            (("body", "label"), "missing"), (("body", "flags", 0), "bool_type"),
            (("body", "flags", 1), "bool_parsing"), (("body", "children", 0, "units"), "missing"),
            (("body", "extra"), "extra_forbidden"),
        ])
        malformed = bind(self.graph, "/ship/no?trial=space", b'{"piece":')
        self.assertEqual([(issue.loc, issue.code) for issue in malformed.issues], [(("body", 9), "json_invalid")])
        unicode = bind(self.graph, "/ship/1", '{"label":"é",'.encode())
        self.assertEqual(unicode.issues[0].loc, ("body", 13))

    def test_missing_null_alias_and_content_type(self):
        self.assertEqual(bind(self.graph, "/ship/1", b"").issues[0].code, "missing")
        self.assertEqual(bind(self.graph, "/ship/1", b"null").issues[0].code, "model_attributes_type")
        wrong_key = bind(self.graph, "/ship/1", b'{"part":{"code":"ok","units":1},"label":null}')
        self.assertEqual([issue.loc for issue in wrong_key.issues], [("body", "piece"), ("body", "part")])
        raw = b'{"piece":{"code":"ok","units":1},"label":null}'
        self.assertEqual(bind(self.graph, "/ship/1", raw, ()).issues[0].input, raw)
        vendor = ((b"content-type", b"application/vendor+json; charset=utf-8"),)
        self.assertIsNone(bind(self.graph, "/ship/1", raw, vendor).status)
        self.assertEqual(bind(self.graph, "/nullable", b"null").values, {"value": None})
        self.assertEqual(bind(self.graph, "/nullable", b"").values, {"value": None})
        self.assertEqual(bind(self.graph, "/raw", b"hello", ()).values, {"value": "hello"})

    def test_embedded_fields_and_scalar_error_identity(self):
        raw = b'{"entity":{"code":"ok","units":true},"loads":["1.25",false]}'
        bound = bind(self.graph, "/embedded", raw)
        self.assertEqual(named_values(bound.values, self.schemas),
                         {"item": {"code": "ok", "units": 1}, "weights": [1.25, 0.0]})
        self.assertEqual(bind(self.graph, "/embedded", b"null").issues[-1].loc, ("body", "loads"))
        self.assertEqual(bind(self.graph, "/embedded", b'{"entity":null}').issues[0].loc, ("body", "entity"))
        self.assertEqual(bind(self.graph, "/finite", b'"Infinity"').issues[0].code, "finite_number")
        self.assertEqual(bind(self.graph, "/strict", b"1.0").issues[0].code, "int_type")

    def test_representation_profile_and_encoding_failure(self):
        for raw in (b"NaN", b"1e999", br'{"label":"\ud800","label":"valid"}', "{}".encode("utf-16"),
                    b"1" * 257, b"[" * 65 + b"0" + b"]" * 65):
            with self.subTest(raw=repr(raw)[:100]), self.assertRaises(UnsupportedJsonBody):
                bind(self.graph, "/ship/1", raw)
        bad = bind(self.graph, "/ship/no", b'{"x":"\xff"}')
        self.assertEqual((bad.status, bad.detail, bad.issues), (400, "There was an error parsing the body", ()))
        with self.assertRaises(UnsupportedParameterValue):
            bind(self.graph, "/strict", b"9223372036854775808")
        self.assertEqual(bind(self.graph, "/strict", b"-9223372036854775808").values["value"], -(1 << 63))
        raw = b"\xef\xbb\xbf" + br'{"piece":{"code":"\ud83d\ude00x","units":1},"label":null}'
        self.assertEqual(bind(self.graph, "/ship/1", raw).values["payload"].fields[0].fields[0], "😀x")

    def test_success_decodes_body_once(self):
        raw = b'{"piece":{"code":"yes","units":1},"label":null}'
        with (patch("json_body.json.loads", wraps=json.loads) as decode,
              patch("json_body.json.dumps", side_effect=AssertionError("unexpected JSON round trip"))):
            bound = bind(self.graph, "/ship/1", raw)
        self.assertIsNone(bound.status)
        self.assertEqual(decode.call_count, 1)
        self.assertIsInstance(bound.values["payload"], TypedRecord)

    def test_a7b_and_a8a_graphs_supply_the_body_plan(self):
        inventory = analyze_routes(INVENTORY, "app", "create_app")
        card = analyze_routes(FIXTURES / "a8a", "main", "create_catalog")
        reserve = bind(inventory, "/reservations", br'{"sku":"notebook","un\u0069ts":0,"units":"2"}')
        self.assertEqual(reserve.values["payload"].fields, ("notebook", 2))
        created = bind(card, "/api/v1/cards/blue", b'{"details":{"label":"Blue"},"count":1}')
        self.assertEqual(created.values["key"], "blue")
        self.assertEqual(created.values["payload"].fields[0].fields, ("Blue", None))

    def test_inspection_and_changed_schema(self):
        changed = BODY_APP.replace("class Part(", "class Entry(").replace("Part", "Entry").replace(
            '    code: str = Field(min_length=2)\n    units: int = Field(ge=1)',
            '    weight: float = Field(ge=1)\n    ref: str = Field(min_length=3)',
        ).replace('validation_alias="piece"', 'validation_alias="unit"').replace(
            "children: list[Entry | None]", "children: list[list[Entry | None]]",
        )
        graph = graph_at(self.root, changed)
        result = bind(graph, "/ship/2", b'{"unit":{"ref":"ref","weight":"1.5"},"label":null,'
                                        b'"children":[[{"ref":"more","weight":2},null]]}')
        self.assertEqual(result.values["payload"].fields[0].model.name, "main:Entry")
        self.assertEqual(result.values["payload"].fields[0].fields, (1.5, "ref"))
        self.assertEqual(result.values["payload"].fields[-1][0][0].fields, (2.0, "more"))
        inspector = run_inspector(self.root, "main:app", emit="bindings")
        self.assertEqual(inspector.returncode, 0, inspector.stderr)
        inspected = json.loads(inspector.stdout)["bindings"]
        view = next(route["json_body"] for route in inspected if route["path"] == "/ship/{batch}")
        self.assertEqual([entry["symbol"]["name"] for entry in view["models"]], ["main:Envelope", "main:Entry"])


def compare_reference(root):
    graph = graph_at(root)
    app = runpy.run_path(str(root / "main.py"))["app"]
    schemas = {model.symbol: model for model in graph.models}
    normal = b'{"piece":{"code":"yes","units":1},"label":null}'
    cases = [
        ("/named-field", b'{"count":1}', JSON),
        ("/named-field", b'{"count":10}', JSON),
        ("/ship/1", normal, JSON),
        ("/ship/2", br'{"piece":{"code":"ok","units":1,"un\u0069ts":"3.0"},"label":null}', JSON),
        ("/ship/2", br'{"piece":{"code":"\ud83d\ude00x","units":true},"label":null,"flags":[1.0,"off",true]}', JSON),
        ("/ship/2", b'{"piece":{"code":"ok","units":1},"label":null,"children":[null,{"code":"xy","units":2}]}', JSON),
        ("/ship/2", b'{"piece":{"code":"ok","units":1},"label":null,"price":"-0.0"}', JSON),
        ("/ship/2", normal, ((b"content-type", b"application/vendor+json; charset=utf-8"),)),
        ("/ship/2", normal, ((b"content-type", b"APPLICATION/JSON"),)),
        ("/ship/2", normal, ((b"content-type", b"text/plain"),)),
        ("/ship/2", normal, ()),
        ("/ship/2", b"\xef\xbb\xbf" + normal, JSON),
        ("/ship/2", b"", JSON),
        ("/ship/2", b"null", JSON),
        ("/ship/2", b"[]", JSON),
        ("/ship/2", b'{"part":{"code":"ok","units":1},"label":null}', JSON),
        ("/ship/2", br'{"piece":{"code":"ok","units":1},"label":null,"unknown":4,"u\u006eknown":5}', JSON),
        ("/ship/2", b'{"piece":{"code":"ok","units":1},"label":null,"flags":[2.5,2,null]}', JSON),
        ("/ship/no?trial=nope", b'{"piece":{"code":"x","units":3.25},"children":[null,{}]}', JSON),
        ("/ship/no", b'{"piece":', JSON),
        ("/ship/no", '{"label":"é",'.encode(), JSON),
        ("/ship/no", b'{"name":"\xff"}', JSON),
        ("/ship/no", b'{} trailing', JSON),
        ("/ship/1", br'{"label":"\q"}', JSON),
        ("/nullable", b"null", JSON),
        ("/nullable", b"", JSON),
        ("/embedded", b'{"entity":{"code":"ok","units":2},"loads":[true,"2.2"]}', JSON),
        ("/embedded", b'{"entity":null}', JSON),
        ("/embedded", b"null", JSON),
        ("/raw", b"hello", ()),
        ("/strict", b"1.0", JSON),
        ("/strict", b"9223372036854775807", JSON),
        ("/finite", b'"NaN"', JSON),
        ("/finite", b'" 1_0 "', JSON),
        ("/finite", b'"1_0"', JSON),
        ("/ship/1", b'{"piece":{"code":"ok","units":"0-_1"},"label":null}', JSON),
    ]
    for target, body, headers in cases:
        bound = bind(graph, target, body, headers)
        response = asyncio.run(asgi_response(app, "POST", target, body, headers))
        status, _, rendered = response
        actual = json.loads(rendered)
        assert status == (bound.status or 200), (target, body, bound, status, actual)
        if status == 422:
            assert_wire_response(response, bound.validation_response())
        elif status == 400:
            assert actual == {"detail": bound.detail}, actual
        else:
            assert named_values(bound.values, schemas) == actual, (target, body, bound, actual)
    # Confirm differences between the reference and the Native representation bounds.
    for body in (normal.decode().encode("utf-16"), normal[:-1] + b',"piece":{"code":"ok","units":1,"ignored":NaN}}',
                 normal[:-1] + br',"piece":{"code":"ok","units":1,"ignored":"\ud800"}}'):
        status, _, _ = asyncio.run(asgi_response(app, "POST", "/ship/1", body, JSON))
        assert status == 200, (body, status)
        try:
            bind(graph, "/ship/1", body)
        except UnsupportedJsonBody:
            pass
        else:
            raise AssertionError(f"expected a Native profile rejection: {body!r}")
    print(f"FastAPI JSON body comparison: {len(cases)}/{len(cases)} match; 3 representation exclusions confirmed.")


def compare_application(graph, app, path, accepts, rejects, observe):
    count = 0
    schemas = {model.symbol: model for model in graph.models}
    for body in (*accepts, *rejects):
        bound = bind(graph, path, body)
        response = asyncio.run(asgi_response(app, "POST", path, body, JSON))
        status, _, rendered = response
        actual = json.loads(rendered)
        if body in rejects:
            assert status == bound.status == 422, (path, body, actual, bound)
            assert_wire_response(response, bound.validation_response())
        else:
            assert status in {200, 201} and bound.status is None, (path, body, actual, bound)
            bound_input, observed_input = observe(named_values(bound.values, schemas), actual)
            assert bound_input == observed_input, (path, bound_input, observed_input)
        count += 1
    return count


def compare_apps(external):
    inventory = analyze_routes(INVENTORY, "app", "create_app")
    package = types.ModuleType("_body_inventory_reference")
    package.__path__ = [str(INVENTORY)]
    sys.modules[package.__name__] = package
    inventory_app = load_reference(INVENTORY / "app.py", package.__name__ + ".app").create_app()
    a7 = compare_application(inventory, inventory_app, "/reservations", (
        br'{"sku":"notebook","un\u0069ts":"2.0"}',
    ), (
        b'{"sku":"notebook","units":1,"extra":true}', b'{"sku":"","units":0}', b"null",
    ), lambda values, actual: (values["payload"], {"sku": actual["sku"], "units": actual["reserved"]}))

    card_root = FIXTURES / "a8a"
    card = analyze_routes(card_root, "main", "create_catalog")
    saved = {name: sys.modules.pop(name, None) for name in ("main", "models", "routes")}
    sys.path.insert(0, str(card_root))
    try:
        card_app = runpy.run_path(str(card_root / "main.py"))["create_catalog"]()
    finally:
        sys.path.pop(0)
        for name, value in saved.items():
            sys.modules.pop(name, None)
            if value is not None:
                sys.modules[name] = value
    a8a = compare_application(card, card_app, "/api/v1/cards/test-card", (
        b'{"details":{"label":"New card"},"count":2}',
    ), (
        b'{"details":{"label":"x"},"count":0}', b'{"details":{"label":"valid"},"count":null}', b"",
    ), lambda values, actual: (
        (values["key"], values["payload"]["details"]["label"], values["payload"]["copies"]),
        (actual["key"], actual["label"], actual["count"]),
    ))

    counts = [f"A7-B {a7}/{a7}", f"A8-A {a8a}/{a8a}"]
    if external is not None:
        graph = analyze_routes(external, "main", "app")
        existing = sys.modules.pop("models", None)
        sys.path.insert(0, str(external.resolve()))
        try:
            app = runpy.run_path(str(external / "main.py"))["app"]
        finally:
            sys.path.pop(0)
            sys.modules.pop("models", None)
            if existing is not None:
                sys.modules["models"] = existing
        a8b = compare_application(graph, app, "/products/", (
            b'{"id":9,"name":"Pen","description":"Blue","price":"3.25","quantity":5}',
        ), (
            b'{"id":9,"name":"Pen","description":"Blue","price":"bad","quantity":null}', b"[]",
        ), lambda values, actual: (values["product"], actual["product"]))
        counts.append(f"A8-B {a8b}/{a8b}")
    print("Original application body comparisons with full 422 wire checks: " + ", ".join(counts) + ".")


def check_v175(library):
    legacy = ctypes.CDLL(str(library.resolve()))
    syntax = legacy.pyr_native_json_syntax_offset
    syntax.argtypes = (ctypes.c_char_p, ctypes.c_size_t)
    syntax.restype = ctypes.c_int64
    graph = analyze_routes(INVENTORY, "app", "create_app")
    plan = graph.match("POST", "/reservations").route.json_plan(graph.models)
    shared = (b'{"sku":"x","units":1}', br'{"sku":"old","s\u006bu":"x","units":1}', b'{"sku":"\xc3\xa9","units":1}')
    for data in shared:
        assert syntax(data, len(data)) == -1, data
    for data in (b'{"sku":}', b'{"sku":"\xff","units":1}', br'{"sku":"\ud800","units":1}', b"NaN"):
        assert syntax(data, len(data)) >= 0, data

    class Scalar(ctypes.Structure):
        _fields_ = [("presence", ctypes.c_int), ("value", ctypes.c_int64)]

    class ScalarField(ctypes.Structure):
        _fields_ = [
            ("name", ctypes.c_char_p), ("name_length", ctypes.c_size_t), ("kind", ctypes.c_int),
            ("nullable", ctypes.c_int), ("fallback", Scalar), ("fields", ctypes.c_void_p),
            ("field_count", ctypes.c_size_t),
        ]

    # Project the overlapping schema into the existing V175 scalar-table ABI.
    # FastAPI-only validation and coercion stay in the schema evaluator.
    kinds = {"i64": 0, "str": 4}
    model, = plan.models
    fields = []
    for field in model.fields:
        name = (field.validation_alias or field.name).encode()
        assert field.required and not field.nullable
        fields.append(ScalarField(name, len(name), kinds[field.type_ref.kind], 0, Scalar(0, 0), None, 0))
    table = (ScalarField * len(fields))(*fields)
    slots = (Scalar * len(fields))()
    bind_native = legacy.pyr_native_json_bind_record
    bind_native.argtypes = (
        ctypes.POINTER(Scalar), ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(ScalarField),
        ctypes.c_size_t, ctypes.c_size_t,
    )
    bind_native.restype = ctypes.c_int
    for data in shared:
        assert bind_native(slots, data, len(data), table, len(table), len(slots)) == 0, data
        native = []
        for field, slot in zip(model.fields, slots, strict=True):
            assert slot.presence == 2
            if field.type_ref.kind == "str":
                first, last = slot.value >> 32, slot.value & 0xffffffff
                native.append(json.loads(data[first:last]))
            else:
                native.append(slot.value)
        assert bind(graph, "/reservations", data).values["payload"].fields == tuple(native)
    print("V175 native C JSON checks: 7/7 syntax outcomes and 3/3 exact-type bindings match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    parser.add_argument("--v175-native", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(JsonBodyTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.v175_native is not None:
        check_v175(args.v175_native)
    if args.reference:
        with tempfile.TemporaryDirectory() as directory:
            compare_reference(Path(directory))
        compare_apps(args.external)
    return 0


if __name__ == "__main__":
    sys.exit(main())
