"""Exercise static HTTP parameter plans and compare them with pinned FastAPI."""

import argparse
import asyncio
import json
import os
import runpy
from dataclasses import asdict
from pathlib import Path
import sys
import tempfile
import unittest
from urllib.parse import unquote

from check_route_graph import FIXTURES, REPO, analyze_routes, run_inspector, write
from http_parameters import UnsupportedParameterValue, bind_http
from model_schema import DeclarationError


APP = """\
from typing import Annotated
from fastapi import Cookie, FastAPI, Header, Path, Query

app = FastAPI(openapi_url=None)
Count = Annotated[int, Query(alias="count", ge=1, le=8)]

@app.get("/probe/{slot:int}/{label}")
def probe(
    token: Annotated[str, Cookie(alias="sid", min_length=2)],
    label: str,
    user_agent: Annotated[str, Header(min_length=1)],
    slot: Annotated[int, Path(ge=1, strict=True)],
    count: Count = 2,
    rate: Annotated[float, Query(ge=0, allow_inf_nan=False)] = 0.5,
    active: Annotated[bool, Cookie(alias="mode")] = False,
    tags: Annotated[list[str], Query(alias="tag", min_length=2, max_length=3)] = [],
    readings: Annotated[list[int], Header(alias="X-Count", max_length=3)] = [],
    fixed: Annotated[str | None, Header(convert_underscores=False)] = None,
    ray_id: Annotated[str | None, Header(convert_underscores=False)] = None,
    fallback: int = Query(0, ge=1),
    variant: str = Query("base", alias="outer", validation_alias="inner"),
):
    return {
        "token": token, "label": label, "user_agent": user_agent, "slot": slot, "count": count,
        "rate": rate, "active": active, "tags": tags, "readings": readings, "fixed": fixed,
        "ray_id": ray_id, "fallback": fallback, "variant": variant,
    }

@app.get("/integer/{value}")
def integer(value: int):
    return {"value": value}

@app.get("/float")
def floating(value: float):
    return {"value": value}

@app.get("/text/{value:int}")
def text(value: str):
    return {"value": value}

@app.get("/alias/{value}")
def aliased(value: Annotated[str, Path(alias="other")]):
    return {"value": value}
"""

NORMAL_HEADERS = ((b"user-agent", b"cli"), (b"cookie", b"sid=ab"))
DUPLICATE_HEADERS = (
    (b"user-agent", b"first"), (b"user-agent", b"second"),
    (b"cookie", b'sid=initial; mode=off'), (b"cookie", b'sid="a\\054b"; mode=YeS'),
    (b"x-count", b"2"), (b"x-count", b"4"), (b"fixed", b""),
    (b"ray-id", b"ignored"), (b"ray_id", b"selected"),
)


def frontend(root, source=APP):
    write(root, {"main.py": source})
    return analyze_routes(root, "main", "app")


def binding_result(graph, target, headers=()):
    matched = graph.match("GET", target)
    assert matched.route is not None and matched.status is None, (target, matched)
    query = target.partition("?")[2].encode("ascii")
    return bind_http(matched.route.http_plan(), matched.parameters, query, headers)


class HttpParameterTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_all_sources_defaults_and_repeated_values(self):
        result = binding_result(frontend(self.root), "/probe/2/%2561?count=1&count=4&tag=x+y&tag=&inner=variant",
                                DUPLICATE_HEADERS)
        self.assertEqual(result.issues, ())
        self.assertEqual(result.values, {
            "token": "a,b", "label": "%61", "user_agent": "first", "slot": 2, "count": 4,
            "rate": 0.5, "active": True, "tags": ("x y", ""), "readings": (2, 4), "fixed": "",
            "ray_id": "selected", "fallback": 0, "variant": "variant",
        })
        self.assertEqual(list(result.values)[:4], ["token", "label", "user_agent", "slot"])

    def test_source_order_missing_and_list_errors(self):
        result = binding_result(frontend(self.root), "/probe/0/box?count=0&rate=nan&tag=one",
                                ((b"x-count", b"bad"), (b"cookie", b"sid=a; mode=nope")))
        self.assertEqual(result.values, {})
        self.assertEqual([(error.loc, error.code) for error in result.issues], [
            (("path", "slot"), "greater_than_equal"),
            (("query", "count"), "greater_than_equal"),
            (("query", "rate"), "finite_number"),
            (("query", "tag"), "too_short"),
            (("header", "user-agent"), "missing"),
            (("header", "X-Count", 0), "int_parsing"),
            (("cookie", "sid"), "string_too_short"),
            (("cookie", "mode"), "bool_parsing"),
        ])
        self.assertEqual(result.issues[3].ctx, {"field_type": "List", "min_length": 2, "actual_length": 1})
        self.assertEqual(result.issues[5].input, "bad")

    def test_numeric_domain_and_percent_decoding(self):
        graph = frontend(self.root)
        for target, expected in (
            ("/integer/%20%2B1_0.000%20", 10),
            ("/integer/-0__1.0", -1),
            ("/integer/-9223372036854775808", -(1 << 63)),
            ("/integer/9223372036854775807", (1 << 63) - 1),
        ):
            self.assertEqual(binding_result(graph, target).values, {"value": expected})
        self.assertEqual(binding_result(graph, "/integer/%2531").issues[0].input, "%31")
        self.assertEqual(binding_result(graph, "/text/3").issues[0].code, "string_type")
        self.assertEqual(binding_result(graph, "/alias/str").issues[0].loc, ("path", "other"))
        negative_zero = binding_result(graph, "/float?value=-0.0").values["value"]
        self.assertEqual(json.dumps(negative_zero), "-0.0")
        for target in ("/integer/9223372036854775808", "/integer/-9223372036854775809", "/float?value=1e999"):
            with self.subTest(target=target), self.assertRaises(UnsupportedParameterValue):
                binding_result(graph, target)

    def test_existing_application_route_bindings(self):
        graph = analyze_routes(FIXTURES / "a8a", "main", "create_catalog")
        route = graph.match("POST", "/api/v1/cards/a%20b")
        plan = route.route.http_plan()
        self.assertEqual(plan.deferred, ("payload", "cards"))
        self.assertEqual(bind_http(plan, route.parameters, b"", ()).values, {"key": "a b"})
        inventory = analyze_routes(REPO / "examples/inventory-service", "app", "create_app")
        query = inventory.match("GET", "/stock/notebook").route.http_plan()
        self.assertEqual(query.parameters, ())
        self.assertEqual(query.deferred, ("snapshot", "first", "second", "fresh"))

    def test_located_invalid_declarations(self):
        for signature, path, text in (
            ("value: Annotated[str, Query()]", "/{value}", "is a path parameter"),
            ("value: Annotated[int, Query(1)]", "/", "function signature"),
            ("value: int = Path(1)", "/{value}", "function signature"),
            ("value: Annotated[int, Path()] = ...", "/{value}", "cannot have explicit defaults"),
            ("value: int = Query('1')", "/", "without coercion"),
            ("value: list[int] = Cookie()", "/", "supported Native HTTP scalar"),
        ):
            source = ("from fastapi import FastAPI, Query, Path, Cookie\nfrom typing import Annotated\n"
                      f"app = FastAPI()\n@app.get({path!r})\ndef endpoint({signature}):\n    return None\n")
            with self.subTest(signature=signature):
                route, = frontend(self.root, source).routes
                with self.assertRaisesRegex(DeclarationError, rf"main\.py:5:\d+: .*{text}"):
                    route.http_plan()

    def test_binding_inspector_shows_resolved_types_and_keys(self):
        frontend(self.root)
        result = run_inspector(self.root, "main:app", emit="bindings")
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)["bindings"][0]
        fields = {parameter["name"]: parameter for parameter in plan["parameters"]}
        self.assertEqual((fields["slot"]["source"], fields["slot"]["type_ref"]["kind"]), ("path", "i64"))
        self.assertEqual(fields["user_agent"]["key"], "user-agent")
        self.assertEqual(fields["variant"]["key"], "inner")
        self.assertTrue(fields["tags"]["repeated"])


async def request(app, target, headers):
    path, _, query = target.partition("?")
    chunks = bytearray()
    status = None

    async def send(message):
        nonlocal status
        if message["type"] == "http.response.start":
            status = message["status"]
        elif message["type"] == "http.response.body":
            chunks.extend(message["body"])

    async def receive():
        return {"type": "http.request", "body": b"", "more_body": False}

    await app({
        "type": "http", "http_version": "1.1", "scheme": "http", "method": "GET",
        "path": unquote(path), "raw_path": path.encode("ascii"), "query_string": query.encode("ascii"),
        "headers": list(headers), "server": ("testserver", 80),
    }, receive, send)
    return status, json.loads(chunks)


def compare_reference(root):
    graph = frontend(root)
    app = runpy.run_path(str(root / "main.py"))["app"]
    cases = [
        ("/probe/1/box", NORMAL_HEADERS),
        ("/probe/2/%2561?count=1&count=4&tag=x+y&tag=&inner=variant", DUPLICATE_HEADERS),
        ("/probe/0/box?count=0&rate=nan&tag=one", ((b"x-count", b"bad"), (b"cookie", b"sid=a; mode=nope"))),
        ("/probe/2/box?rate=-0.0&tag=a&tag=b&tag=c&tag=d", NORMAL_HEADERS),
        ("/probe/2/box?rate=1e_2&outer=ignored&inner=chosen", NORMAL_HEADERS),
        ("/probe/2/box?count=8&variant=ignored", ((b"user-agent", "latin-é".encode("latin-1")),
                                                 (b"cookie", b"sid=%61%62"))),
        ("/probe/1/box?count=9&rate=-1", ((b"user-agent", b""), (b"cookie", b"sid=ab; mode=%30"))),
        ("/probe/2/box?rate=1e999", NORMAL_HEADERS),
        ("/probe/2/box", ()),
        ("/integer/%20%2B1_0.000%20", ()),
        ("/integer/9223372036854775807", ()),
        ("/integer/-9223372036854775808", ()),
        ("/integer/%2531", ()),
        ("/integer/%D9%A1", ()),
        ("/integer/1.0_0", ()),
        ("/integer/-0__1.0", ()),
        ("/integer/%C2%A011%C2%A0", ()),
        ("/float?value=-0.0", ()),
        ("/float?value=1__0", ()),
        ("/float?value=1._0", ()),
        ("/float?value=", ()),
        ("/text/3", ()),
        ("/alias/str", ()),
    ]
    for target, headers in cases:
        actual = binding_result(graph, target, headers)
        status, body = asyncio.run(request(app, target, headers))
        assert status == (422 if actual.issues else 200), (target, actual, status, body)
        if actual.issues:
            expected = [{key: entry.get(key) for key in ("loc", "type", "input", "ctx")}
                        for entry in body["detail"]]
            observed = [{"loc": list(issue.loc), "type": issue.code,
                         "input": issue.input, "ctx": issue.ctx} for issue in actual.issues]
            assert json.dumps(observed, sort_keys=True) == json.dumps(expected, sort_keys=True), (
                target, observed, expected,
            )
        else:
            assert json.dumps(actual.values, sort_keys=True) == json.dumps(body, sort_keys=True), (
                target, actual.values, body,
            )
    print(f"FastAPI HTTP parameter comparison: {len(cases)}/{len(cases)} match.")


def compare_external(root):
    root = root.resolve()
    graph = analyze_routes(root, "main", "app")
    sys.path.insert(0, os.fspath(root))
    try:
        app = runpy.run_path(str(root / "main.py"))["app"]
    finally:
        sys.path.pop(0)
    for path in ("/products/1", "/products/0001", "/products/%32", "/products/no"):
        result = binding_result(graph, path)
        status, response = asyncio.run(request(app, path, ()))
        if result.issues:
            assert status == 422 and len(result.issues) == len(response["detail"]) == 1
            issue, = result.issues
            error, = response["detail"]
            assert (issue.loc, issue.code, issue.input) == (tuple(error["loc"]), error["type"], error["input"])
        else:
            assert status == 200 and response["id"] == result.values["product_id"]
    print("A8-B HTTP path parameter comparison: 4/4 match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(HttpParameterTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        with tempfile.TemporaryDirectory() as directory:
            compare_reference(Path(directory))
        if args.external:
            compare_external(args.external)
    return 0


if __name__ == "__main__":
    sys.exit(main())
