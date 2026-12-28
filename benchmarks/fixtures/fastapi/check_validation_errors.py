"""Verify the common validation response against the pinned FastAPI wire format."""

import argparse
import asyncio
import ctypes
import json
from pathlib import Path
import runpy
import sys
import tempfile
import unittest

from check_route_graph import analyze_routes, write
from json_body import bind_request
from oracle import asgi_response, assert_wire_response
from validation_errors import (
    FIXED_MESSAGES, LENGTH_MESSAGES, NUMERIC_MESSAGES, UnsupportedRequestInput, ValidationIssue,
    error_object, render_validation_response,
)


JSON = ((b"content-type", b"application/json"),)
COMBINED = JSON + ((b"x-check", b"bad"), (b"cookie", b"sid=x"))
APP = """\
from typing import Annotated
from fastapi import Cookie, FastAPI, Header, HTTPException, Query
from pydantic import BaseModel, ConfigDict, Field

app = FastAPI(openapi_url=None)

class Marker(BaseModel):
    glyph: str = Field(max_length=1)
    needed: str = Field(min_length=1)

class Packet(BaseModel):
    model_config = ConfigDict(extra="forbid")
    mark: Marker = Field(alias="data")
    active: bool
    limit: int = Field(ge=2)
    frames: list[int] = Field(max_length=1)
    floor: float = Field(ge=0.0000001)
    ceiling: float = Field(lt=-0.0)
    bound: float = Field(ge=2067039618619645.2)

@app.post("/inspect/{ticket}")
def scan(
    ticket: int, payload: Packet, order: Annotated[int, Query()],
    x_check: Annotated[bool, Header()], token: Annotated[str, Cookie(alias="sid", min_length=2)],
):
    return {"ticket": ticket}

@app.post("/user-error/{ticket}")
def user_error(ticket: int):
    raise HTTPException(status_code=409, detail="application conflict")
"""
MIXED_INPUT = (
    '{"data":{"glyph":"한😀","needed":""},"active":null,"limit":false,"frames":[1,2],'
    '"floor":0,"ceiling":0,"bound":0,"extra":{"text":"한\\n\\t\\"\\\\끝","flag":true}}'
).encode("utf-8")
UNICODE_SYNTAX = '{"memo":"한😀","data":}'.encode("utf-8")
TARGET = "/inspect/no?order=bad"


def renamed_fixture():
    source = APP.replace("Marker", "Indicator").replace("Packet", "Shipment").replace(
        "    glyph: str = Field(max_length=1)\n    needed: str = Field(min_length=1)\n",
        "    required: str = Field(min_length=2)\n    symbol: str = Field(max_length=2)\n",
    ).replace('alias="data"', 'alias="entry"')
    body = MIXED_INPUT.decode().replace('"data"', '"entry"').replace('"glyph":"한😀"', '"symbol":"한😀글"')
    return source, body.replace('"needed"', '"required"').encode()


def frontend(root, source=APP):
    write(root, {"main.py": source})
    return analyze_routes(root, "main", "app")


def evaluate(graph, target, body, headers=JSON):
    match = graph.match("POST", target)
    assert match.status is None and match.route is not None, target
    return bind_request(match.route.http_plan(), match.route.json_plan(graph.models), match.parameters,
                        target.partition("?")[2].encode("ascii"), headers, body)


class ValidationResponseTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.graph = frontend(self.root)

    def test_error_field_presence_order_and_encoding(self):
        bound = evaluate(self.graph, TARGET, MIXED_INPUT, COMBINED)
        response = bound.validation_response()
        self.assertEqual(response.status, 422)
        self.assertEqual(response.headers, ((b"content-length", str(len(response.body)).encode()),
                                            (b"content-type", b"application/json")))
        detail = json.loads(response.body)["detail"]
        self.assertEqual([item["loc"][0] for item in detail], ["path", "query", "header", "cookie"] + ["body"] * 9)
        self.assertEqual(list(detail[0]), ["type", "loc", "msg", "input"])
        nested = detail[4]
        self.assertEqual(list(nested), ["type", "loc", "msg", "input", "ctx"])
        self.assertEqual(nested["loc"], ["body", "data", "glyph"])
        self.assertEqual(nested["msg"], "String should have at most 1 character")
        self.assertEqual(nested["input"], "한😀")
        self.assertIsNone(detail[6]["input"])
        self.assertIs(detail[7]["input"], False)
        self.assertEqual(detail[8]["input"], [1, 2])
        self.assertEqual(detail[-1]["input"], {"text": '한\n\t"\\끝', "flag": True})
        self.assertIn("한😀".encode("utf-8"), response.body)
        self.assertIn(br'\n\t\"\\', response.body)

    def test_unicode_syntax_offset_and_precedence(self):
        target = "/inspect/no?order=bad"
        bound = evaluate(self.graph, target, UNICODE_SYNTAX, COMBINED)
        detail = json.loads(bound.validation_response().body)["detail"]
        self.assertEqual(len(detail), 1)
        self.assertEqual(detail[0], {
            "type": "json_invalid", "loc": ["body", UNICODE_SYNTAX.decode().index("}")],
            "msg": "JSON decode error", "input": {}, "ctx": {"error": "Expecting value"},
        })
        self.assertNotEqual(detail[0]["loc"][1], UNICODE_SYNTAX.index(b"}"))

    def test_numeric_context_and_float_display(self):
        bound = evaluate(self.graph, TARGET, MIXED_INPUT, COMBINED)
        errors = {issue.loc[-1]: error_object(issue) for issue in bound.issues}
        self.assertEqual(errors["floor"]["ctx"], {"ge": 1e-7})
        self.assertEqual(errors["floor"]["msg"], "Input should be greater than or equal to 0.0000001")
        self.assertEqual(errors["ceiling"]["msg"], "Input should be less than -0")
        self.assertEqual(errors["bound"]["msg"], "Input should be greater than or equal to 2067039618619645.3")

    def test_schema_edits_change_error_locations_and_messages(self):
        changed, body = renamed_fixture()
        graph = frontend(self.root, changed)
        bound = evaluate(graph, TARGET, body, COMBINED)
        detail = json.loads(bound.validation_response().body)["detail"]
        self.assertEqual(detail[4]["loc"], ["body", "entry", "required"])
        self.assertEqual(detail[4]["msg"], "String should have at least 2 characters")
        self.assertEqual(detail[5]["loc"], ["body", "entry", "symbol"])
        self.assertEqual(detail[5]["msg"], "String should have at most 2 characters")

    def test_unsupported_input_and_user_errors_do_not_render_422(self):
        for raw in ("{}".encode("utf-16"), b'{"number":NaN}', br'{"text":"\ud800"}'):
            with self.subTest(raw=raw), self.assertRaises(UnsupportedRequestInput):
                evaluate(self.graph, TARGET, raw)
        invalid_utf8 = evaluate(self.graph, TARGET, b'{"x":"\xff"}')
        self.assertEqual(invalid_utf8.status, 400)
        self.assertIsNone(invalid_utf8.validation_response())
        dispatch = evaluate(self.graph, "/user-error/1", b"")
        self.assertEqual(dispatch.values, {"ticket": 1})
        self.assertIsNone(dispatch.validation_response())

    def test_renderer_does_not_mask_internal_errors(self):
        with self.assertRaisesRegex(ValueError, "unrecognized validation error code"):
            render_validation_response([ValidationIssue(("body",), "internal", None)])
        with self.assertRaisesRegex(ValueError, "requires at least one issue"):
            render_validation_response(())


def check_native_offset(library):
    native = ctypes.CDLL(str(library.resolve())).pyr_native_json_syntax_offset
    native.argtypes = (ctypes.c_char_p, ctypes.c_size_t)
    native.restype = ctypes.c_int64
    byte_offset = native(UNICODE_SYNTAX, len(UNICODE_SYNTAX))
    with tempfile.TemporaryDirectory() as directory:
        bound = evaluate(frontend(Path(directory)), TARGET, UNICODE_SYNTAX, COMBINED)
    assert byte_offset == UNICODE_SYNTAX.index(b"}")
    assert bound.issues[0].loc == ("body", len(UNICODE_SYNTAX[:byte_offset].decode("utf-8")))
    assert bound.issues[0].loc[1] != byte_offset
    print("V175 byte offset and FastAPI Unicode character offset distinguished.")


def compare_message_catalog():
    from pydantic_core import PydanticKnownError

    # FastAPI constructs json_invalid itself; the ASGI cases cover its message.
    samples = [(code, None) for code in FIXED_MESSAGES if code != "json_invalid"]
    for code, (key, _) in NUMERIC_MESSAGES.items():
        bounds = (2, 3.5) if code == "multiple_of" else (
            2, -7, 0.0000001, 1e20, -0.0, 2067039618619645.2, -81426158934462.62,
            sys.float_info.max, float.fromhex("0x0.0000000000001p-1022"),
        )
        samples.extend((code, {key: value}) for value in bounds)
    for code, (key, _, unit) in LENGTH_MESSAGES.items():
        for count in (0, 1, 2):
            ctx = {key: count}
            if unit == "item":
                ctx.update(field_type="List", actual_length=3 if code == "too_long" else 0)
            samples.append((code, ctx))
    samples.append(("too_long", {"field_type": "List", "max_length": 1, "actual_length": None}))
    for code, ctx in samples:
        actual = error_object(ValidationIssue(("body", "value"), code, None, ctx))
        assert actual["msg"] == PydanticKnownError(code, ctx).message(), actual
    print(f"Pydantic validation messages: {len(samples)}/{len(samples)} match.")


def compare_reference(root):
    graph = frontend(root)
    app = runpy.run_path(str(root / "main.py"))["app"]
    cases = (
        (TARGET, MIXED_INPUT, COMBINED),
        (TARGET, UNICODE_SYNTAX, COMBINED),
        (TARGET, MIXED_INPUT, JSON),
        (TARGET, b"null", COMBINED),
        (TARGET, b"", COMBINED),
        (TARGET, MIXED_INPUT, ()),
        ("/inspect/1?order=1", b"[]", ((b"content-type", b"application/vendor+json"),)),
    )
    for target, body, headers in cases:
        compiled = evaluate(graph, target, body, headers).validation_response()
        assert compiled is not None
        assert_wire_response(asyncio.run(asgi_response(app, "POST", target, body, headers)), compiled)
    status, _, body = asyncio.run(asgi_response(app, "POST", "/user-error/1"))
    assert status == 409 and json.loads(body) == {"detail": "application conflict"}
    source, body = renamed_fixture()
    renamed = frontend(root, source)
    renamed_app = runpy.run_path(str(root / "main.py"))["app"]
    response = evaluate(renamed, TARGET, body, COMBINED).validation_response()
    assert_wire_response(asyncio.run(asgi_response(renamed_app, "POST", TARGET, body, COMBINED)), response)
    total = len(cases) + 1
    print(f"Combined FastAPI 422 wire comparisons: {total}/{total} match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--v175-native", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ValidationResponseTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.v175_native is not None:
        check_native_offset(args.v175_native)
    if args.reference:
        compare_message_catalog()
        with tempfile.TemporaryDirectory() as directory:
            compare_reference(Path(directory))
    return 0


if __name__ == "__main__":
    sys.exit(main())
