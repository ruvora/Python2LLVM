"""Compare Native binding output with the existing pinned-reference corpus."""

import argparse
import json
import math
from pathlib import Path
import re
import subprocess
import tempfile

from check_http_parameters import APP, DUPLICATE_HEADERS, NORMAL_HEADERS
from check_json_body import BODY_APP, JSON, named_values
from check_model_schema import INVENTORY
from check_route_graph import FIXTURES, write
from check_service_ir import lower
from json_body import bind_request
from route_graph import service_analyzer
from service_ir import compiler_input
from validation_errors import UnsupportedRequestInput, json_input


def native_value(encoded, schemas):
    kind, value = encoded["kind"], encoded.get("value")
    if kind == "record":
        model = schemas[value["model"]["name"]]
        return {
            field.name: native_value(item, schemas)
            for field, item in zip(model.fields, value["fields"], strict=True)
        }
    if kind == "list":
        return [native_value(item, schemas) for item in value]
    return value


def compare(compiler, root, module, entry, cases, *, verify_records=False):
    analyzer, graph = service_analyzer(root, module, entry)
    plan = compiler_input(graph, analyzer)
    models = {model.symbol: model for model in graph.models}
    schemas = {model.symbol.name: model for model in graph.models}
    batches = {}
    for method, target, body, headers in cases:
        match = graph.match(method, target)
        route = match.route
        assert route is not None and match.status is None, (target, match)
        index = graph.routes.index(route)
        query = target.partition("?")[2].encode("ascii")
        request = {
            "path": match.parameters,
            "query": list(query),
            "headers": [(list(name), list(value)) for name, value in headers],
            "body": list(body),
        }
        try:
            expected = bind_request(route.http_plan(), route.json_plan(graph.models),
                                    match.parameters, query, headers, body)
        except UnsupportedRequestInput:
            expected = None
        batches.setdefault(index, []).append((target, expected, request))

    checked = 0
    for index, batch in batches.items():
        # Only the developer harness uses this envelope. Candidate request bytes
        # go directly to the Rust binding entry point without rewriting the JSON.
        payload = json.dumps(plan) + "\n" + json.dumps([case[2] for case in batch])
        result = subprocess.run(
            [str(compiler), "bind-service", str(index)], input=payload,
            check=False, capture_output=True, encoding="utf-8",
        )
        assert result.returncode == 0, result.stderr
        for (target, expected, _), got in zip(batch, json.loads(result.stdout), strict=True):
            if expected is None:
                assert "arguments" not in got and got["rejection"]["status"] is None, (target, got)
                assert got["response"] is None, (target, got)
            elif expected.status is not None:
                assert "arguments" not in got, (target, got)
                assert got["rejection"] == {
                    "status": expected.status, "detail": expected.detail,
                    "issues": [
                        {"loc": list(issue.loc), "code": issue.code, "input": json_input(issue.input),
                         "ctx": issue.ctx} for issue in expected.issues
                    ],
                }, (target, got, expected)
                reference = expected.validation_response()
                if reference is not None:
                    body = reference.body
                else:
                    body = json.dumps({"detail": expected.detail}, ensure_ascii=False,
                                      separators=(",", ":")).encode()
                assert got["response"] == {
                    "status": expected.status,
                    "content_type": "application/json",
                    "content_length": len(body),
                    "body": list(body),
                }, (target, bytes(got["response"]["body"]), body)
            else:
                actual = {name: native_value(value, schemas) for name, value in got["arguments"]}
                wanted = named_values(expected.values, models)
                assert actual == wanted, (target, actual, wanted)
                declared_order = [arg["name"] for arg in plan["routes"][index]["boundary"]["arguments"]]
                assert list(actual) == [name for name in declared_order if name in wanted]
                for name, value in wanted.items():
                    if type(value) is float:
                        assert math.copysign(1, actual[name]) == math.copysign(1, value)
            checked += 1
        body_models = plan["routes"][index]["boundary"]["body"]["models"]
        if verify_records and body_models:
            proof = lower(compiler, plan, "--records", str(index))["verified_records"]
            assert "VerifiedMir" in proof and "operation: Record(" in proof
            for model in body_models:
                assert f'<bind:{model["symbol"]["name"]}>' in proof, proof
    return checked


def post(target, body, headers=JSON):
    return ("POST", target, body, headers)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    compiler = args.compiler.resolve()
    cases = [
        ("A7-B", INVENTORY, "app", "create_app", [
            post("/reservations", br'{"sku":"notebook","un\u0069ts":"2.0"}'),
            post("/reservations", b'{"sku":"notebook","units":1,"extra":true}'),
            post("/reservations", b'{"sku":"","units":0}'), post("/reservations", b"null"),
        ]),
        ("A8-A", FIXTURES / "a8a", "main", "create_catalog", [
            post("/api/v1/cards/test-card", b'{"details":{"label":"New card"},"count":2}'),
            post("/api/v1/cards/test-card", b'{"details":{"label":"x"},"count":0}'),
            post("/api/v1/cards/test-card", b'{"details":{"label":"valid"},"count":null}'),
            post("/api/v1/cards/test-card", b""),
        ]),
    ]
    if args.external is not None:
        cases.append(("A8-B", args.external.resolve(), "main", "app", [
            post("/products/", b'{"id":9,"name":"Pen","description":"Blue","price":"3.25","quantity":5}'),
            post("/products/", b'{"id":9,"name":"Pen","description":"Blue","price":"bad","quantity":null}'),
            post("/products/", b"[]"),
        ]))
    for label, root, module, entry, requests in cases:
        print(f"{label}: {compare(compiler, root, module, entry, requests, verify_records=True)}/{len(requests)} Native bindings and verified record constructors")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        write(root, {"main.py": APP})
        http_cases = [
            ("/probe/2/%2561?count=3&count=4&tag=x+y&tag=&inner=variant", DUPLICATE_HEADERS),
            ("/probe/0/box?count=0&rate=nan&tag=one", ((b"x-count", b"bad"), (b"cookie", b"sid=a; mode=nope"))),
            ("/probe/3/test", NORMAL_HEADERS), ("/text/3", ()), ("/alias/str", ()),
            ("/integer/%2531", ()), ("/integer/-0__1.0", ()), ("/integer/0-_1", ()),
            ("/integer/0-01", ()), ("/integer/%20%2B1_0.000%20", ()),
            ("/integer/-9223372036854775808", ()), ("/integer/9223372036854775807", ()),
            ("/integer/9223372036854775808", ()), ("/integer/-9223372036854775809", ()),
            ("/float?value=-0.0", ()), ("/float?value=+1_0+", ()), ("/float?value=1e999", ()),
        ]
        count = compare(compiler, root, "main", "app",
                        [("GET", target, b"", headers) for target, headers in http_cases])
        print(f"Path, query, header, cookie and numeric bounds: {count}/{len(http_cases)}")
        # Projection of model_dump() is outside this synthetic binding fixture.
        body_source = re.sub(r"(?m)^    return .*", "    return None", BODY_APP)
        write(root, {"main.py": body_source})
        normal = b'{"piece":{"code":"yes","units":1},"label":null}'
        body_cases = [
            post("/named-field", b'{"count":1}'), post("/named-field", b'{"count":10}'),
            post("/ship/1", normal), post("/ship/2", br'{"piece":{"code":"ok","units":1,"un\u0069ts":"3.0"},"label":null}'),
            post("/ship/2", br'{"piece":{"code":"\ud83d\ude00x","units":true},"label":null,"flags":[1.0,"off",true]}'),
            post("/ship/2", b'{"piece":{"code":"ok","units":1},"label":null,"children":[null,{"code":"xy","units":2}]}'),
            post("/ship/2", normal, ((b"content-type", b"application/vendor+json; charset=utf-8"),)),
            post("/ship/2", normal, ()), post("/ship/2", b"\xef\xbb\xbf" + normal),
            post("/ship/2", b""), post("/ship/2", b"null"), post("/ship/2", b"[]"),
            post("/ship/2", br'{"piece":{"code":"ok","units":1},"label":null,"unknown":4,"u\u006eknown":5}'),
            post("/ship/2", b'{"piece":{"code":"ok","units":1},"label":null,"z":1,"a":2}'),
            post("/ship/no?trial=nope", b'{"piece":{"code":"x","units":3.25},"children":[null,{}]}'),
            post("/ship/no", b'[0,-0,1e20,1e-7,-0.0,1.23000]'),
            post("/ship/no", b'{"piece":'), post("/ship/no", '{"label":"é",'.encode()),
            post("/ship/no", b'{"name":"\xff"}'), post("/ship/no", b'{} trailing'),
            post("/ship/1", br'{"label":"\q"}'), post("/ship/1", b'[1,]'),
            post("/ship/1", b'{"piece":0,}'), post("/ship/1", b'[NaN,]'),
            post("/nullable", b"null"), post("/nullable", b""),
            post("/embedded", b'{"entity":{"code":"ok","units":2},"loads":[true,"2.2"]}'),
            post("/embedded", b'{"entity":null}'), post("/embedded", b"null"),
            post("/raw", b"hello", ()), post("/strict", b"1.0"), post("/strict", b"9223372036854775807"),
            post("/strict", b"-9223372036854775809"), post("/strict", b"1" * 257),
            post("/finite", b'"NaN"'), post("/finite", b'" 1_0 "'), post("/finite", b'"1_0"'),
            post("/ship/1", b"NaN"), post("/ship/1", b"1e999"), post("/ship/1", "{}".encode("utf-16")),
            post("/ship/1", br'{"label":"\ud800","label":"valid"}'),
            post("/ship/1", b"[" * 65 + b"0" + b"]" * 65),
        ]
        count = compare(compiler, root, "main", "app", body_cases)
        print(f"JSON aliases, nested/list fields, defaults and ordered errors: {count}/{len(body_cases)}")
        changed = body_source.replace("/named-field", "/renamed/{label}").replace(
            "def create(item: Item)", "def create(label: str, item: Item)").replace(
            "count: Annotated[int, LIMIT]", 'amount: Annotated[float, Field(alias="entry", ge=2)]')
        write(root, {"main.py": changed})
        changed_cases = [post("/renamed/plus", b'{"entry":"2.5"}'), post("/renamed/minus", b'{"entry":1}')]
        count = compare(compiler, root, "main", "app", changed_cases, verify_records=True)
        print(f"Changed route, field name, alias and type: {count}/{len(changed_cases)}")


if __name__ == "__main__":
    main()
