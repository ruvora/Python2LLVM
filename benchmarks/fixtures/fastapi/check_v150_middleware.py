"""Compare Native HTTP middleware to the pinned CPython HTTP server."""

import argparse
import ast
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
from time import sleep
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import build, refused, serve, service_fixture
from check_service_safety import build as build_sanitized
from check_v120_adoption import digest
from check_v150_cweather import observe

ROOT = Path(__file__).resolve().parents[3]
FROZEN = ROOT / "docs/benchmarks/evidence/v1.5.0/a1/cweather-tcp.json"
ORIGIN = "https://weather.example"
ORIGIN_HEADERS = {"Origin": ORIGIN}

APP = """
import asyncio
import os
from fastapi import Depends, FastAPI, HTTPException, Request
from fastapi.exceptions import RequestValidationError
from fastapi.middleware.cors import CORSMiddleware as CrossOrigin
from fastapi.responses import JSONResponse, PlainTextResponse
from typing import AsyncIterator

app = FastAPI(openapi_url=None)
counts = {"acquired": 0, "cleaned": 0}

@app.middleware("http")
async def inner(req: Request, call_next):
    if req.headers.get("x-inner") == "reject":
        return PlainTextResponse("inner rejected", status_code=403, media_type=None)
    result = await call_next(req)
    result.headers.append("x-order", "inner")
    result.headers["vary"] = "Accept"
    result.set_cookie("first", "value", path="/", httponly=True, samesite="strict")
    return result

app.add_middleware(
    CrossOrigin, allow_origins=["https://weather.example"], allow_credentials=True,
    allow_headers=["X-Allowed"], allow_methods=["GET", "PUT"], expose_headers=["X-Order"],
    allow_private_network=True,
)

@app.middleware("http")
async def outer(req: Request, call_next):
    if req.headers.get("authorization") != os.environ["A3_TEST_TOKEN"]:
        return JSONResponse({"detail": "unauthorized"}, status_code=401, media_type=None)
    result = await call_next(req)
    result.headers.append("x-order", "outer")
    result.set_cookie("second", "ok", max_age=8, secure=True)
    return result

@app.exception_handler(409)
async def conflict(req, exc):
    return JSONResponse({"handler": "status"}, status_code=411, headers={"x-handler": "status"}, media_type=None)

@app.exception_handler(HTTPException)
async def http_fault(req, exc):
    return PlainTextResponse("endpoint handler", status_code=410, headers={"x-handler": "exception"}, media_type=None)

async def invalid(req, exc):
    return JSONResponse({"handler": "validation"}, status_code=422, headers={"x-handler": "validation"})

app.add_exception_handler(RequestValidationError, invalid)

@app.exception_handler(Exception)
async def unhandled(req, exc):
    return PlainTextResponse("server handler", status_code=500, headers={"x-handler": "server"})

async def lease() -> AsyncIterator[int]:
    counts["acquired"] = counts["acquired"] + 1
    try:
        yield 1
    finally:
        counts["cleaned"] = counts["cleaned"] + 1

@app.get("/work")
async def work(n: int, token: int = Depends(lease, scope="request")) -> int:
    return n + token

@app.get("/slow")
async def slow(token: int = Depends(lease, scope="request")) -> int:
    await asyncio.sleep(1.2)
    return token

@app.get("/phase/{key}")
async def phase(key: str) -> int:
    return counts[key]

@app.get("/conflict")
def rejected() -> int:
    raise HTTPException(status_code=409, detail="conflict")

@app.get("/endpoint-error")
def endpoint_error() -> int:
    raise HTTPException(status_code=418, detail="endpoint error")

@app.get("/handled-500")
def handled_500() -> int:
    raise HTTPException(status_code=500, detail="handled 500")

@app.get("/unhandled")
def unhandled_route(n: int) -> int:
    return 1 // n
"""

CORS_COLLECTION = """
from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware

app = FastAPI(openapi_url=None)
origins: list[str] = ["https://first.example"]
registered = origins
unrelated: list[str] = ["https://first.example"]

app.add_middleware(CORSMiddleware, allow_origins=registered)

@app.get("/origin")
async def origin_count() -> int:
    return len(origins)

@app.post("/unrelated")
async def extend_unrelated() -> int:
    unrelated.append("https://second.example")
    return len(unrelated)
"""

CORS_MUTATION_ROUTE = """
@app.post("/mutate")
async def mutate_route() -> int:
BODY
    return 1
"""

CORS_HELPERS = """
def append_origin(values: list[str]) -> None:
    values.append("https://second.example")

def forward(values: list[str]) -> None:
    append_origin(values)
"""

ALLOCATION = """
from fastapi import FastAPI
from fastapi.responses import PlainTextResponse
from pydantic import BaseModel

app = FastAPI(openapi_url=None)

class Payload(BaseModel):
    count: int

history: list[Payload] = [Payload(count=0)]

@app.middleware("http")
async def marker(req, call_next):
    result = await call_next(req)
    result.headers["x-order"] = "outer"
    return result

@app.exception_handler(Exception)
async def failure(req, exc):
    return PlainTextResponse("server handler", status_code=500, headers={"x-handler": "server"})

@app.get("/seed")
async def seed() -> int:
    return len(history)

@app.get("/allocate")
async def allocate(n: int) -> int:
    owned = Payload(count=n)
    history.append(owned)
    return owned.count
"""

CWEATHER_STUB = """
from pydantic import BaseModel

class RootMessage(BaseModel):
    message: str

@app.get("/weather")
def weather(city: str) -> int:
    return 42
"""


def cweather_source(source, reference):
    path = source / "main.py"
    assert digest(path) == reference["source"]["main.py"], "use the pinned CWeather source bytes"
    tree = ast.parse(path.read_bytes())
    selected = []
    for node in tree.body:
        if isinstance(node, ast.Import) and [item.name for item in node.names] == ["os"]:
            selected.append(node)
        elif isinstance(node, ast.ImportFrom) and node.module in {"fastapi", "fastapi.middleware.cors"}:
            selected.append(node)
        elif (isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name)
              and node.targets[0].id in {"FRONTEND_URL", "origins", "app"}):
            selected.append(node)
        elif (isinstance(node, ast.Expr) and isinstance(node.value, ast.Call)
              and isinstance(node.value.func, ast.Attribute) and node.value.func.attr == "add_middleware"):
            selected.append(node)
        elif isinstance(node, ast.FunctionDef) and node.name == "root":
            selected.append(node)
    assert len(selected) == 8, [ast.unparse(node) for node in selected]
    root = selected.pop()
    # Carry the original response value into the supported typed return form.
    returned = root.body[0]
    assert isinstance(returned, ast.Return) and isinstance(returned.value, ast.Dict)
    root.returns = ast.Name(id="RootMessage")
    root.body[0] = ast.Return(value=ast.Call(
        func=ast.Name(id="RootMessage"), args=[],
        keywords=[ast.keyword(arg=key.value, value=value)
                  for key, value in zip(returned.value.keys, returned.value.values, strict=True)],
    ))
    return "\n\n".join(map(ast.unparse, selected)) + "\n" + CWEATHER_STUB + "\n" + ast.unparse(root) + "\n"


def cweather_cases(port, reference):
    cases = [case for case in reference["cases"] if case["case"] in {
        "root", "preflight-allowed", "preflight-rejected", "validation-error",
    }]
    assert len(cases) == 4
    for case in cases:
        actual = observe(port, case["case"], case["method"], case["target"], case["request_headers"])
        assert actual == case, (actual, case)
    success = next(case for case in reference["cases"] if case["case"] == "success")
    actual = observe(port, "success", success["method"], success["target"], success["request_headers"])
    assert actual["status"] == success["status"] and actual["headers"] == success["headers"], actual
    alternate = {"Origin": "https://second.example", "Access-Control-Request-Method": "GET"}
    return observe(port, "runtime-origin", "OPTIONS", "/weather", alternate)


def wire(port, path, *, method="GET", headers=None):
    connection = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        connection.request(method, path, headers={"Connection": "close", **(headers or {})})
        response = connection.getresponse()
        fields = {}
        for name, value in response.getheaders():
            if name.lower() not in {"date", "server", "connection", "content-length", "transfer-encoding"}:
                fields.setdefault(name.lower(), []).append(value)
        return response.status, fields, response.read()
    finally:
        connection.close()


def verify(port):
    token = {"Authorization": "Bearer synthetic-a3-token"}
    headers = ORIGIN_HEADERS | token
    early = wire(port, "/work?n=3", headers=ORIGIN_HEADERS)
    assert early[0] == 401 and "x-order" not in early[1] and "access-control-allow-origin" not in early[1], early
    inner = wire(port, "/work?n=3", headers=headers | {"X-Inner": "reject"})
    assert inner[0] == 403 and inner[1]["x-order"] == ["outer"], inner
    assert early[1]["content-type"] == ["application/json"], early
    assert inner[1]["content-type"] == ["text/plain; charset=utf-8"], inner
    phase = lifecycle(port, headers)
    assert phase == {"acquired": 0, "cleaned": 0}, phase
    preflight = {"Access-Control-Request-Method": "PUT", "Access-Control-Request-Private-Network": "true"}
    allowed = wire(port, "/work", method="OPTIONS", headers=headers | preflight | {"Access-Control-Request-Headers": "x-allowed"})
    assert allowed[0] == 200 and allowed[1]["access-control-allow-private-network"] == ["true"], allowed
    denied = wire(port, "/work", method="OPTIONS", headers=headers | preflight | {
        "Origin": "https://denied.example", "Access-Control-Request-Method": "PATCH",
        "Access-Control-Request-Headers": "x-denied",
    })
    assert denied[0] == 400 and denied[2] == b"Disallowed CORS origin, method, headers", denied
    good = wire(port, "/work?n=3", headers=headers)
    assert good[0] == 200 and good[2] == b"4" and good[1]["x-order"] == ["inner", "outer"], good
    assert good[1]["vary"] == ["Accept, Origin"] and len(good[1]["set-cookie"]) == 2, good
    cases = [
        wire(port, "/work", headers=headers), wire(port, "/conflict", headers=headers),
        wire(port, "/endpoint-error", headers=headers), wire(port, "/absent", headers=headers),
        wire(port, "/handled-500", headers=headers), wire(port, "/unhandled?n=0", headers=headers),
    ]
    assert [item[0] for item in cases] == [422, 411, 410, 404, 410, 500], cases
    assert cases[1][1]["content-type"] == ["application/json"], cases[1]
    assert cases[2][1]["content-type"] == ["text/plain; charset=utf-8"], cases[2]
    assert all(item[1]["x-order"] == ["inner", "outer"] for item in cases[:-1]), cases
    assert "x-order" not in cases[-1][1] and "access-control-allow-origin" not in cases[-1][1], cases[-1]
    return [early, inner, phase, allowed, denied, good, *cases]


def lifecycle(port, headers):
    return {key: json.loads(wire(port, "/phase/" + key, headers=headers)[2]) for key in ("acquired", "cleaned")}


def cancellation(port):
    headers = {"Authorization": "Bearer synthetic-a3-token"}
    with socket.create_connection(("127.0.0.1", port), timeout=3) as client:
        client.sendall(b"GET /slow HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer synthetic-a3-token\r\n\r\n")
        for _ in range(30):
            state = lifecycle(port, headers)
            if state == {"acquired": 1, "cleaned": 0}:
                break
            sleep(0.02)
        else:
            raise AssertionError(state)
        client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    for _ in range(40):
        state = lifecycle(port, headers)
        if state == {"acquired": 1, "cleaned": 1}:
            break
        sleep(0.02)
    else:
        raise AssertionError(state)
    assert lifecycle(port, headers) == state


def verify_cors_collections(cli, work):
    source, project = service_fixture(work / "collections", CORS_COLLECTION)
    output = work / "collections.elf"
    build(cli, project, output, host="generalized-http.a")

    def compare(port):
        def preflight(origin):
            return wire(port, "/origin", method="OPTIONS", headers={
                "Origin": origin, "Access-Control-Request-Method": "GET",
            })

        assert wire(port, "/origin")[2] == b"1"
        before = preflight("https://first.example"), preflight("https://second.example")
        assert wire(port, "/unrelated", method="POST")[2] == b"2"
        assert wire(port, "/origin")[2] == b"1"
        after = preflight("https://first.example"), preflight("https://second.example")
        assert [response[0] for response in before] == [200, 400] and before == after
        return before

    with cpython_server(source.parent, "main:app") as port:
        reference = compare(port)
    with serve(output) as port:
        assert compare(port) == reference

    cases = [
        ("", '    origins.append("https://second.example")', "main.py"),
        ("", '    alias = registered\n    alias.append("https://second.example")', "main.py"),
        ("", '    registered[0] = "https://second.example"', "main.py"),
        ("", "    del registered[0]", "main.py"),
        ("from helpers import forward\n", "    forward(registered)", "helpers.py"),
    ]
    (source.parent / "helpers.py").write_text(CORS_HELPERS, encoding="utf-8")
    for extra, body, name in cases:
        source.write_text(extra + CORS_COLLECTION + CORS_MUTATION_ROUTE.replace("BODY", body), encoding="utf-8")
        refused(cli, project, output, "cannot mutate a CORS configuration collection", source_name=name)
    return len(cases)


def verify_explicit_json_null(cli, work):
    app = APP.replace('{"detail": "unauthorized"}, status_code=401', 'None, status_code=401')
    app = app.replace('{"handler": "status"}, status_code=411', 'None, status_code=411')
    source, project = service_fixture(work / "explicit-json-null", app)
    output = work / "explicit-json-null.elf"
    build(cli, project, output, host="generalized-io.a")

    def replies(port):
        return (
            wire(port, "/work?n=3", headers=ORIGIN_HEADERS),
            wire(port, "/conflict", headers=ORIGIN_HEADERS | {"Authorization": "Bearer synthetic-a3-token"}),
        )

    with cpython_server(source.parent, "main:app") as port:
        expected = replies(port)
    for status, reply in zip((401, 411), expected, strict=True):
        assert reply[0] == status and reply[1]["content-type"] == ["application/json"] and reply[2] == b"null", reply
    with serve(output) as port:
        assert replies(port) == expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--cweather", type=Path, required=True)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--receipt", type=Path)
    args = parser.parse_args()
    frozen = json.loads(FROZEN.read_text(encoding="utf-8"))
    with tempfile.TemporaryDirectory(prefix="v150-middleware-") as directory:
        work = Path(directory)
        _, plain = service_fixture(work / "plain", """
from fastapi import FastAPI
app = FastAPI(openapi_url=None)
@app.get("/")
def answer() -> int:
    return 42
""")
        plain_elf = work / "plain.elf"
        build(args.cli, plain, plain_elf, host="generalized-http.a")
        assert b"pyr_service_run_middleware" not in subprocess.check_output(["nm", plain_elf])
        source, project = service_fixture(work / "pipeline", APP)
        elf = work / "middleware.elf"
        with patch.dict(os.environ, {"A3_TEST_TOKEN": "Bearer synthetic-a3-token"}):
            build(args.cli, project, elf, host="generalized-io.a")
            assert b"pyr_service_run_middleware" in subprocess.check_output(["nm", elf])
            assert b"synthetic-a3-token" not in elf.read_bytes()
            with cpython_server(source.parent, "main:app") as port:
                expected = verify(port)
            with serve(elf, forbidden_diagnostic="Sanitizer") as port:
                assert verify(port) == expected
            with serve(elf) as port:
                cancellation(port)
            with patch.dict(os.environ):
                del os.environ["A3_TEST_TOKEN"]
                with cpython_server(source.parent, "main:app") as port:
                    missing_secret = wire(port, "/work?n=1", headers=ORIGIN_HEADERS)
                with serve(elf) as port:
                    assert missing_secret[0] == 500 and wire(port, "/work?n=1", headers=ORIGIN_HEADERS) == missing_secret

            if args.compiler:
                sanitized = work / "sanitized.elf"
                fault = work / "fault.elf"
                build_sanitized(args.compiler, args.host, source.parent, "main", "app", "preserve", sanitized)
                with serve(sanitized, forbidden_diagnostic="Sanitizer") as port:
                    assert verify(port) == expected
                allocate, _ = service_fixture(work / "allocation", ALLOCATION)
                build_sanitized(args.compiler, args.host, allocate.parent, "main", "app", "preserve",
                                work / "allocation.elf", fault_output=fault, fault_route=1, fault_after=0)
                with serve(fault, forbidden_diagnostic="Sanitizer") as port:
                    assert wire(port, "/seed")[2] == b"1"
                    error = wire(port, "/allocate?n=1")
                    assert error[0] == 500 and error[1]["x-handler"] == ["server"], error
                    assert "x-order" not in error[1], error
                    assert wire(port, "/seed")[2] == b"1"
                    recovered = wire(port, "/allocate?n=2")
                    assert recovered[0] == 200 and recovered[1]["x-order"] == ["outer"], recovered
                    assert wire(port, "/seed")[2] == b"2"

            verify_explicit_json_null(args.cli, work)
            for old, new, message in (
                ('allow_credentials=True,', 'allow_credentials=True, allow_origin_regex=".*",', "CORS origin regex is unsupported"),
                ('os.environ["A3_TEST_TOKEN"]', '"literal-token"', "credentials must be read"),
                ('result = await call_next(req)', 'result = await call_next(Request({}))', "continuation once"),
                ('result.headers["vary"] = "Accept"', 'result.headers["content-length"] = "1"', "transport-owned HTTP header"),
                ('{"detail": "unauthorized"}, status_code=401', 'status_code=401', "JSONResponse requires an explicit content argument"),
                ('{"handler": "status"}, status_code=411', 'status_code=411', "JSONResponse requires an explicit content argument"),
            ):
                source.write_text(APP.replace(old, new, 1), encoding="utf-8")
                refused(args.cli, project, elf, message)
            source.write_text(APP, encoding="utf-8")

        mutation_cases = verify_cors_collections(args.cli, work)
        slice_source, slice_project = service_fixture(work / "cors", cweather_source(args.cweather, frozen))
        slice_elf = work / "cors.elf"
        with patch.dict(os.environ, {"FRONTEND_URL": ORIGIN}):
            build(args.cli, slice_project, slice_elf, host="generalized-http.a")
            assert ORIGIN.encode() not in slice_elf.read_bytes()
            with cpython_server(slice_source.parent, "main:app") as port:
                assert cweather_cases(port, frozen)["status"] == 400
            with serve(slice_elf) as port:
                assert cweather_cases(port, frozen)["status"] == 400
        with patch.dict(os.environ, {"FRONTEND_URL": "https://second.example"}):
            with serve(slice_elf) as port:
                result = observe(port, "runtime-origin", "OPTIONS", "/weather", {
                    "Origin": "https://second.example", "Access-Control-Request-Method": "GET",
                })
                assert result["status"] == 200 and result["headers"]["access-control-allow-origin"] == "https://second.example", result

    if args.receipt:
        args.receipt.write_text(json.dumps({"cweather_cors_tcp": 4, "cweather_success_headers": True, "pipeline_tcp": len(expected),
                                           "cors_mutation_rejections": mutation_cases, "response_constructor_defaults": True,
                                           "cancellation": True, "plain_entry_separation": True,
                                           "sanitizer_and_injection": bool(args.compiler)},
                                          indent=2) + "\n", encoding="utf-8")
    print("Native middleware TCP, frozen CWeather CORS responses, ordering and cleanup PASS")


if __name__ == "__main__":
    main()
