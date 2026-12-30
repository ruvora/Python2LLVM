"""Compare independently hosted CPython and compiled Native services over TCP."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.client import HTTPConnection
from importlib.metadata import packages_distributions
import json
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

from check_model_schema import INVENTORY
from check_resource_lifetimes import native_function_fixture
from check_route_graph import FIXTURES
from check_service_product import (
    CHECKPOINT_APP, DEPENDENCY_ORDER_APP, build, dependency_order_requests,
    refused, serve, service_fixture, tcp_request,
)
from check_service_safety import disconnect
from oracle import reference_cases
from route_graph import LOCKED_FASTAPI_IMPORT_ROOTS, STDLIB_VERSION_ROOTS


WIRE_HEADERS = ("content-type", "content-length", "allow", "location")
HOLDOUT = FIXTURES / "a5_holdout"


@contextmanager
def cpython_server(root, entry, *, factory=False, sequential=False):
    command = [
        sys.executable, "-B", __file__, "--reference", entry,
        str(int(factory)), str(int(sequential)),
    ]
    with tempfile.TemporaryFile() as log, subprocess.Popen(
        command, cwd=root, stdout=log, stderr=log,
    ) as process:
        try:
            for _ in range(400):
                log.seek(0)
                ready = re.search(rb"Uvicorn running on http://127\.0\.0\.1:(\d+)", log.read())
                if ready:
                    yield int(ready.group(1))
                    return
                if process.poll() is not None:
                    break
                time.sleep(0.025)
            log.seek(0)
            raise AssertionError(log.read().decode(errors="replace"))
        finally:
            if process.poll() is None:
                process.terminate()
            status = process.wait(timeout=10)
            log.seek(0)
            assert status in (0, -signal.SIGTERM), log.read().decode(errors="replace")


def run_reference(entry, factory, sequential):
    import asyncio
    from importlib import import_module

    import uvicorn

    sys.path.insert(0, str(Path.cwd()))
    module, attr = entry.split(":")
    app = getattr(import_module(module), attr)
    if int(factory):
        app = app()
    if int(sequential):
        lock = asyncio.Lock()

        async def guarded(scope, receive, send):
            if scope["type"] == "http":
                async with lock:
                    await app(scope, receive, send)
            else:
                await app(scope, receive, send)

        handler = guarded
    else:
        handler = app
    uvicorn.run(handler, host="127.0.0.1", port=0)


def raw_response(port, method, path, body=b""):
    status, headers, wire = tcp_request(port, method, path, body)
    return status, tuple(headers.get(name) for name in WIRE_HEADERS), wire


def compare_request(native, cpython, method, path, payload=b""):
    expected = raw_response(cpython, method, path, payload)
    observed = raw_response(native, method, path, payload)
    assert observed == expected, (method, path, expected, observed)
    return observed[0], observed[2]


def compare(native, cpython, cases):
    for case in cases:
        method, path, payload, status = case
        observed, _ = compare_request(native, cpython, method, path, payload or b"")
        assert observed == status, (case, observed)


def check_a4_reviews(product, root):
    dependencies, _ = service_fixture(root / "dependency-order", DEPENDENCY_ORDER_APP)
    with (serve(product / "dependency-order.elf") as native,
          cpython_server(dependencies.parent, "main:app") as cpython):
        dependency_order_requests(native, cpython, compare=compare_request)

    checkpoints, _ = service_fixture(root / "checkpoints", CHECKPOINT_APP)
    with (serve(product / "checkpoints.elf") as native,
          cpython_server(checkpoints.parent, "main:app") as cpython):
        compare(native, cpython, [
            ("POST", "/wait", '{"count":7,"label":"한글"}'.encode(), 200),
            ("POST", "/wait", b'{"label":"missing"}', 422),
            ("GET", "/quick", None, 200),
            ("GET", "/invalid-response", None, 500),
        ])
    print("a4 review TCP: 9 dependency-order and 4 checkpoint/error cases")


def check_borrowed_transport(cli, work):
    app = work / "borrowed-request"
    _, project = service_fixture(app, """\
from typing import Annotated
from fastapi import Cookie, FastAPI, Header
from pydantic import BaseModel

app = FastAPI(openapi_url=None)

class Payload(BaseModel):
    count: int

@app.post("/probe/{key}")
async def probe(key: str, payload: Payload, samples: Annotated[list[int], Header(alias="x-sample")],
                token: Annotated[str, Cookie(alias="sid")]) -> int:
    return payload.count + len(key) + 10 * samples[0] + samples[1] + len(token)
""")
    output = work / "borrowed-request.elf"
    build(cli, project, output)

    def post(port, padding, payload):
        conn = HTTPConnection("127.0.0.1", port, timeout=3)
        try:
            conn.putrequest("POST", "/probe/%ED%95%9C", skip_accept_encoding=True)
            conn.putheader("Content-Type", "application/json")
            conn.putheader("Content-Length", len(payload))
            conn.putheader("X-Sample", "2")
            conn.putheader("x-sample", "3")
            conn.putheader("Cookie", "sid=ok")
            conn.putheader("Connection", "close")
            for index in range(padding):
                conn.putheader(f"X-Padding-{index}", "padding")
            conn.endheaders(payload)
            response = conn.getresponse()
            return response.status, tuple(response.getheader(name) for name in WIRE_HEADERS), response.read()
        finally:
            conn.close()

    with serve(output) as native, cpython_server(app, "main:app") as cpython:
        for padding, payload, status in (
            (0, b'{"count":7}', 200),
            (12, b'{"count":7}', 200),
            (12, b'{"count":"bad"}', 422),
        ):
            observed = post(native, padding, payload)
            assert observed == post(cpython, padding, payload), observed
            assert observed[0] == status, observed
            if status == 200:
                assert observed[2] == b"33", observed
    print("a3 borrowed transport TCP: duplicate headers, larger header set, cookie and body matched")


def check_inventory(output, root):
    with serve(output) as native, cpython_server(root.parent, root.name + ".app:create_app", factory=True) as cpython:
        compare(native, cpython, [
            ("GET", "/stock/notebook", None, 200),
            ("GET", "/stock/no%20such%20sku", None, 404),
            ("GET", "/stock/notebook/?a=3", None, 307),
            ("POST", "/reservations", b'{"units":null,"unexpected":2}', 422),
            ("POST", "/reservations", b'{"sku":"notebook",', 422),
            ("POST", "/reservations", b'{"sku":"notebook","units":6}', 409),
        ])
        assert raw_response(native, "GET", "/stock/notebook")[2] == b'{"sku":"notebook","available":5}'

        prefix = (b"POST /reservations HTTP/1.1\r\nHost: testserver\r\n"
                  b"Content-Type: application/json\r\nContent-Length: 100\r\n\r\n{")
        for port in (native, cpython):
            disconnect(port, prefix)
        compare(native, cpython, [("GET", "/stock/notebook", None, 200)])

        def reserve(port):
            payload = b'{"sku":"notebook","units":2}'
            with ThreadPoolExecutor(max_workers=3) as clients:
                replies = list(clients.map(
                    lambda _: raw_response(port, "POST", "/reservations", payload), range(3),
                ))
            assert sorted(status for status, _, _ in replies) == [201, 201, 409]
            successful = [json.loads(wire) for status, _, wire in replies if status == 201]
            assert all(item["visits"] == [1, 1, 2] for item in successful)
            assert sorted(item["remaining"] for item in successful) == [1, 3]
            return Counter(replies)

        assert reserve(native) == reserve(cpython)
        compare(native, cpython, [("GET", "/stock/notebook", None, 200)])
        assert raw_response(native, "GET", "/stock/notebook")[2] == b'{"sku":"notebook","available":1}'
    print("A7-B TCP: 8 ordered cases and 3 concurrent reservations per server")


def check_cards(output, root, cases):
    prefix = "/api/v1/cards"
    with serve(output) as native, cpython_server(root, "main:create_catalog", factory=True, sequential=True) as cpython:
        compare(native, cpython, [(method, path, body, status)
                                  for _, method, path, body, status, _ in cases])
        compare(native, cpython, [
            ("GET", prefix + "/summary/?probe=%2F", None, 307),
            ("POST", prefix + "/utf8", '{"details":{"label":"한글"},"tags":["é"]}'.encode(), 201),
            ("GET", prefix + "/%75tf8", None, 200),
            ("DELETE", prefix + "/utf8", None, 204),
        ])
        for port in (native, cpython):
            key = prefix + "/overlap"
            assert raw_response(port, "POST", key, b'{"details":{"label":"Before"}}')[0] == 201
            with ThreadPoolExecutor(max_workers=2) as clients:
                replace = clients.submit(raw_response, port, "PUT", key, b'{"details":{"label":"After"}}')
                delete = clients.submit(raw_response, port, "DELETE", key)
                assert replace.result()[0] in (200, 404)
                assert delete.result()[0] == 204
            assert raw_response(port, "GET", key)[0] == 404
        compare(native, cpython, [("GET", prefix + "/summary", None, 200)])
        assert raw_response(native, "GET", prefix + "/summary")[2] == b'{"size":0}'
    print(f"A8-A TCP: {len(cases) + 5} ordered cases and overlapping PUT/DELETE under the sequential policy")


def check_products(output, root, cases):
    with serve(output) as native, cpython_server(root, "main:app", sequential=True) as cpython:
        compare(native, cpython, [(method, path, body, status)
                                  for _, method, path, body, status, _ in cases])
        item = {"id": 83, "name": "Held", "description": "x" * (1 << 18), "price": 0.99, "quantity": 2}
        payload = json.dumps(item).encode()
        post = (b"POST /products/ HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n"
                b"Content-Type: application/json\r\n"
                + f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
        for port in (native, cpython):
            disconnect(port, post, wait_for_head=True)
        compare(native, cpython, [
            ("GET", "/products/83", None, 200),
            ("GET", "/products/", None, 200),
        ])
        assert json.loads(raw_response(native, "GET", "/products/83")[2]) == item
    print(f"A8-B TCP: {len(cases) + 2} ordered cases and a response reset after committed append")


def check_holdout(cli, work):
    root = work / "parcel-ledger"
    shutil.copytree(HOLDOUT, root)
    output = work / "parcel-ledger.elf"
    project = root / "pyrustc.toml"
    base = "/depot/parcels"
    build(cli, project, output)
    with serve(output) as native, cpython_server(root, "ledger.bootstrap:open_ledger",
                                               factory=True, sequential=True) as cpython:
        payload = '{"mark":{"text":"Ångström","comment":"한글"},"pieces":7}'.encode()
        compare(native, cpython, [
            ("GET", base + "/totals", None, 200),
            ("POST", base + "/bay%20one", payload, 201),
            ("GET", base + "/bay%20one", None, 200),
            ("POST", base + "/bay%20one", payload, 409),
            ("POST", base + "/bad", b'{"mark":{"text":"X"},"pieces":0}', 422),
            ("GET", base + "/limit/10", None, 200),
            ("GET", base + "/limit/no", None, 404),
            ("GET", base + "/limit/1", None, 422),
            ("DELETE", base + "/bay%20one", None, 204),
            ("GET", base + "/bay%20one", None, 404),
            ("GET", base + "/totals", None, 200),
        ])
        assert raw_response(native, "GET", base + "/totals")[2] == b'{"bays":0}'

    routes = root / "ledger/endpoints.py"
    original = routes.read_text(encoding="utf-8")
    schema = root / "ledger/schema.py"
    schema.write_text(schema.read_text(encoding="utf-8").replace('alias="pieces"', 'alias="cartons"'),
                      encoding="utf-8")
    changed = original.replace('/limit/{pieces:int}', '/weight/{pieces:int}')
    routes.write_text(changed, encoding="utf-8")
    build(cli, project, output)
    with serve(output) as native, cpython_server(root, "ledger.bootstrap:open_ledger",
                                               factory=True, sequential=True) as cpython:
        compare(native, cpython, [
            ("GET", base + "/limit/4", None, 404),
            ("GET", base + "/weight/4", None, 200),
            ("POST", base + "/updated", b'{"mark":{"text":"Box"},"pieces":4}', 422),
            ("POST", base + "/updated", b'{"mark":{"text":"Box"},"cartons":4}', 201),
        ])

    routes.write_text(changed.replace('{pieces:int}', '{pieces:float}'), encoding="utf-8")
    refused(cli, project, output, "unsupported parameter declaration", source_name="ledger/endpoints.py")
    routes.write_text(changed, encoding="utf-8")
    project.write_text(project.read_text().replace('"sequential"', '"preserve"'), encoding="utf-8")
    refused(cli, project, output, "sync_equivalence", source_name="ledger/endpoints.py")
    print("Independent parcel ledger: 11 TCP cases, 4 after source changes, 2 rejected configurations")


def check_project_resolution(cli, work):
    sources = {
        "sample/settings.py": """\
from pydantic import BaseModel, Field

class Startup(BaseModel):
    quota: int = Field(ge=1)

PUBLIC = ["inventory"]
OFFSET = 7
""",
        "sample/api/main.py": """\
from fastapi import FastAPI
from ..settings import PUBLIC as tags
from sample.api import routes as catalog

app = FastAPI(openapi_url=None)
app.include_router(catalog.router, prefix="/v1", tags=tags)
""",
        "sample/api/routes.py": """\
from typing import Annotated
from fastapi import APIRouter, Depends
import sample.settings as settings
from ..settings import PUBLIC as catalog_tags

router = APIRouter(tags=catalog_tags)

async def offset() -> int:
    return settings.OFFSET

@router.get("/fixed", tags=catalog_tags)
async def fixed() -> int:
    return 1

@router.get("/{item_id}")
async def item(item_id: int, step: Annotated[int, Depends(offset)]) -> int:
    return item_id + step
""",
    }
    initializers = {
        "sample/__init__.py": "from .settings import Startup\nfirst = Startup(quota=1)\n",
        "sample/api/__init__.py": "from ..settings import Startup\nsecond = Startup(quota=2)\n",
    }
    layouts = {
        "regular": initializers,
        "namespace": {},
        "mixed": {"sample/api/__init__.py": initializers["sample/api/__init__.py"]},
    }
    cases = [
        ("GET", "/v1/fixed", None, 200),
        ("GET", "/v1/5", None, 200),
        ("GET", "/v1/-2", None, 200),
        ("GET", "/v1/%ED%95%9C%EA%B8%80", None, 422),
        ("POST", "/v1/5", None, 405),
        ("GET", "/v1/5/?a=x", None, 307),
        ("GET", "/unknown", None, 404),
    ]
    entry = "sample.api.main:app"
    for name, package_files in layouts.items():
        app = work / f"a1-{name}"
        for path, text in (sources | package_files).items():
            source = app / path
            source.parent.mkdir(parents=True, exist_ok=True)
            source.write_text(text, encoding="utf-8")
        template = (FIXTURES / "v120-a0/pyrustc.toml").read_text(encoding="utf-8")
        project = app / "pyrustc.toml"
        project.write_text(template.replace("hello-fastapi", app.name).replace("main:app", entry),
                           encoding="utf-8")
        output = work / f"{app.name}.elf"
        build(cli, project, output)
        with serve(output) as native, cpython_server(app, entry) as cpython:
            compare(native, cpython, cases)
            assert raw_response(native, "GET", "/v1/fixed")[2] == b"1"
            assert raw_response(native, "GET", "/v1/5")[2] == b"12"

    app = work / "a1-regular"
    project = app / "pyrustc.toml"
    output = work / "a1-regular.elf"
    settings = app / "sample/settings.py"
    settings.write_text("import missing_package\n" + sources["sample/settings.py"], encoding="utf-8")
    refused(cli, project, output,
            "unsupported or unresolved import 'missing_package'\n"
            "  imported 'sample.settings' at sample/__init__.py:1:1",
            source_name="sample/settings.py")
    settings.write_text(sources["sample/settings.py"], encoding="utf-8")

    initializer = app / "sample/__init__.py"
    initializer.write_text(initializers["sample/__init__.py"] + 'print("unsupported initializer effect")\n',
                           encoding="utf-8")
    refused(cli, project, output, "unsupported dynamic declaration or registration",
            source_name="sample/__init__.py")
    initializer.write_text(initializers["sample/__init__.py"].replace("quota=1", "quota=0"),
                           encoding="utf-8")
    reference = subprocess.run([sys.executable, "-B", "-c", "import sample.api.main"],
                               cwd=app, capture_output=True, text=True, check=False)
    assert reference.returncode == 1 and "ValidationError" in reference.stderr, reference
    refused(cli, project, output, "invalid model state initializer", source_name="sample/__init__.py")
    print("a1 project resolution: 21 TCP cases across 3 layouts; 3 CLI refusals preserve the ELF")


def check_reserved_namespace_roots(cli, work):
    lock = FIXTURES / "requirements-linux-amd64.txt"
    locked = {line.partition("==")[0] for line in lock.read_text(encoding="utf-8").splitlines() if line}
    roots = {
        root for root, owners in packages_distributions().items()
        if root != "__pycache__" and any(re.sub(r"[-_.]+", "-", owner).lower() in locked for owner in owners)
    }
    assert roots == LOCKED_FASTAPI_IMPORT_ROOTS, (roots - LOCKED_FASTAPI_IMPORT_ROOTS,
                                                  LOCKED_FASTAPI_IMPORT_ROOTS - roots)

    build_stdlib = set(json.loads(subprocess.check_output([
        "/usr/bin/python3", "-I", "-c", "import json,sys; print(json.dumps(sorted(sys.stdlib_module_names)))",
    ])))
    difference = build_stdlib ^ sys.stdlib_module_names
    assert difference == STDLIB_VERSION_ROOTS, (difference - STDLIB_VERSION_ROOTS, STDLIB_VERSION_ROOTS - difference)

    app = work / "a1-namespace"
    source = app / "sample/api/main.py"
    original = source.read_text(encoding="utf-8")
    for name in ("starlette", "uvicorn", "annotationlib", "compression"):
        local = app / name
        local.mkdir()
        (local / "local.py").write_text("VALUE = 42\n", encoding="utf-8")
        source.write_text(f"from {name}.local import VALUE\n" + original, encoding="utf-8")
        ref = subprocess.run([sys.executable, "-B", "-c", "import sample.api.main"],
                             cwd=app, capture_output=True, text=True, check=False)
        assert ref.returncode == 1 and f"ModuleNotFoundError: No module named '{name}.local'" in ref.stderr, ref
        refused(cli, app / "pyrustc.toml", work / "a1-namespace.elf",
                f"sample/api/main.py:1:1: unsupported or unresolved import '{name}.local'",
                source_name="sample/api/main.py")
    source.write_text(original, encoding="utf-8")
    print("a1 reserved namespace roots: 4 CPython and CLI refusals preserve the ELF; inventories matched")


def check_function_yield_cleanup(cli, work):
    app = work / "function-cleanup"
    project = native_function_fixture(app)
    output = work / "function-cleanup.elf"
    build(cli, project, output)
    count = 0
    with serve(output) as native, cpython_server(app, "main:app") as cpython:
        for path, status, events in (
            ("/probe?n=5", 200, [1, 2, 2, 100, 20, 20, 10]),
            ("/probe?n=bad", 422, [1, 2, 2, 20, 20, 10]),
            ("/partial", 409, [1, 2, 3, 20, 10]),
            ("/raised", 409, [1, 2, 20, 10]),
            ("/exit-error", 409, [1, 2, 4, 40, 20, 10]),
        ):
            observed, _ = compare_request(native, cpython, "GET", path)
            assert observed == status, (path, observed)
            for index, event in enumerate(events, start=count):
                observed, value = compare_request(native, cpython, "GET", f"/events/{index}")
                assert (observed, json.loads(value)) == (200, event), (path, index, value, event)
            count += len(events)
            observed, trace = compare_request(native, cpython, "GET", "/events/count")
            assert (observed, json.loads(trace)) == (200, count), (path, trace, count)
    print("a2 function-scoped yield TCP: 5 request outcomes and LIFO cleanup traces matched")


def check_request_yield_cleanup(cli, work):
    app = work / "request-cleanup"
    _, project = service_fixture(app, """\
from fastapi import Depends, FastAPI, HTTPException, Request
from leases import events, inner, lease, refuse, broken, context, lifecycle

app = FastAPI(openapi_url=None, lifespan=lifecycle)
app.state.flags = {"active": 0}

@app.get("/probe")
async def probe(n: int, a: int = Depends(inner, scope="function"),
                hit: int = Depends(inner, scope="function"),
                bypass: int = Depends(inner, scope="function", use_cache=False),
                b: int = Depends(lease), fresh: int = Depends(lease, use_cache=False)) -> int:
    events.append(100)
    return n + a + hit + bypass + b + fresh

@app.get("/partial")
async def partial(a: int = Depends(lease), b: int = Depends(refuse)) -> int:
    return a + b

@app.get("/raised")
async def raised(a: int = Depends(lease)) -> int:
    raise HTTPException(409, "endpoint failed")

@app.get("/priority")
async def priority(n: int, a: int = Depends(broken), b: int = Depends(lease)) -> int:
    return n + a + b

@app.get("/empty", status_code=204)
async def empty(a: int = Depends(broken)) -> None:
    return None

@app.get("/context")
async def check(request: Request, a: int = Depends(context)) -> str:
    observed = getattr(request.state, "marker", 0)
    if observed == 1 and a == 2:
        return "isolated"
    return "invalid"

@app.get("/events/count")
async def count() -> int:
    return len(events)

@app.get("/events/{index}")
async def event(index: int) -> int:
    return events[index]
""")
    (app / "leases.py").write_text("""\
from contextlib import asynccontextmanager
from typing import AsyncIterator
from fastapi import Depends, HTTPException, Request

events: list[int] = []

@asynccontextmanager
async def lifecycle(app):
    try:
        yield
    finally:
        flags = app.state.flags
        if flags["active"] != 0:
            raise HTTPException(409, "shutdown before request cleanup")

async def outer() -> AsyncIterator[int]:
    events.append(1)
    try:
        yield 7
    finally:
        events.append(10)

async def inner(token: int = Depends(outer)) -> AsyncIterator[int]:
    events.append(2)
    value = token + 1
    try:
        yield value
    finally:
        events.append(token + 13)

async def lease(token: int = Depends(outer)) -> AsyncIterator[int]:
    events.append(5)
    try:
        yield token
    finally:
        events.append(token + 43)

async def refuse() -> AsyncIterator[int]:
    events.append(3)
    if len(events) > 0:
        raise HTTPException(409, "acquisition failed")
    yield 1

async def broken() -> AsyncIterator[int]:
    events.append(4)
    try:
        yield 1
    finally:
        events.append(40)
        raise HTTPException(418, "cleanup wins")

async def context(request: Request) -> AsyncIterator[int]:
    flags = request.app.state.flags
    flags["active"] = flags["active"] + 1
    marker = getattr(request.state, "marker", 0)
    request.state.marker = marker + 1
    try:
        yield 2
    finally:
        observed = getattr(request.state, "marker", 0)
        if observed == 1:
            events.append(1)
        else:
            events.append(0)
        exit_flags = request.app.state.flags
        exit_flags["active"] = exit_flags["active"] - 1
""", encoding="utf-8")
    output = work / "request-cleanup.elf"
    build(cli, project, output)
    count = 0
    with (serve(output, shutdown_error="Native request cleanup failed after body handoff Accepted",
                forbidden_diagnostic="Native lifespan shutdown failed") as native,
          cpython_server(app, "main:app") as cpython):
        for path, status, events in (
            ("/probe?n=5", 200, [1, 2, 2, 5, 5, 100, 20, 20, 50, 50, 10]),
            ("/probe?n=bad", 422, [1, 2, 2, 5, 5, 20, 20, 50, 50, 10]),
            ("/partial", 409, [1, 5, 3, 50, 10]),
            ("/raised", 409, [1, 5, 50, 10]),
            ("/priority?n=bad", 418, [4, 1, 5, 50, 10, 40]),
            ("/priority?n=5", 200, [4, 1, 5, 50, 10, 40]),
            ("/empty", 204, [4, 40]),
        ):
            assert compare_request(native, cpython, "GET", path)[0] == status
            for index, event in enumerate(events, start=count):
                assert compare_request(native, cpython, "GET", f"/events/{index}") == (200, str(event).encode())
            count += len(events)
            assert compare_request(native, cpython, "GET", "/events/count") == (200, str(count).encode())
        with ThreadPoolExecutor(max_workers=4) as workers:
            results = workers.map(lambda _: compare_request(native, cpython, "GET", "/context"), range(12))
            assert list(results) == [(200, b'"isolated"')] * 12
        for index in range(count, count + 12):
            assert compare_request(native, cpython, "GET", f"/events/{index}") == (200, b"1")
    print("a2 request-scoped yield TCP: 7 outcomes, cleanup priority, cache and 12 isolated request frames matched")


def check_native_lifespan(cli, work):
    app = work / "bounded-lifespan"
    _, project = service_fixture(app, """\
from fastapi import FastAPI, Request
from lifetimes import managed

app = FastAPI(openapi_url=None, lifespan=managed)
app.state.flags = {"ready": 0, "visits": 0}

@app.get("/state")
async def status(request: Request) -> int:
    flags = request.app.state.flags
    flags["visits"] = flags["visits"] + 1
    return flags["ready"]
""")
    source = app / "lifetimes.py"
    lifecycle = """\
from contextlib import asynccontextmanager
from fastapi import HTTPException

@asynccontextmanager
async def managed(app):
    flags = app.state.flags
    flags["ready"] = flags["ready"] + 1
    try:
        yield
    finally:
        shutdown = app.state.flags
        if shutdown["ready"] != 1 or shutdown["visits"] != 1:
            raise HTTPException(409, "unexpected lifecycle order")
        shutdown["ready"] = 0
"""
    source.write_text(lifecycle, encoding="utf-8")
    output = work / "bounded-lifespan.elf"
    build(cli, project, output)
    with serve(output) as native, cpython_server(app, "main:app") as cpython:
        assert compare_request(native, cpython, "GET", "/state") == (200, b"1")
        assert compare_request(native, cpython, "GET", "/")[0] == 404

    # A socket failure after startup still runs shutdown. With zero visits the
    # shutdown hook reports its error, which makes execution observable.
    with socket.socket() as occupied:
        occupied.bind(("127.0.0.1", 0))
        occupied.listen()
        address = f"127.0.0.1:{occupied.getsockname()[1]}"
        collision = subprocess.run([output, "--listen", address],
                                   capture_output=True, text=True, timeout=5)
    assert collision.returncode == 1 and f"cannot bind IPv4 {address}" in collision.stderr, collision
    assert collision.stderr.count("Native lifespan shutdown failed") == 1, collision
    assert "Python2LLVM service listening" not in collision.stderr, collision

    source.write_text(lifecycle.replace('flags["ready"] = flags["ready"] + 1',
                                        'raise HTTPException(409, "startup failed")'), encoding="utf-8")
    build(cli, project, output)
    failed = subprocess.run([output, "--listen", "127.0.0.1:0"], capture_output=True, text=True, timeout=5)
    assert failed.returncode == 3 and "Native lifespan startup failed" in failed.stderr, failed
    assert "Python2LLVM service listening" not in failed.stderr, failed

    source.write_text(lifecycle.replace('if shutdown["ready"] != 1 or shutdown["visits"] != 1:',
                                        'if shutdown["ready"] == 1 and shutdown["visits"] == 1:'), encoding="utf-8")
    build(cli, project, output)
    with (serve(output, shutdown_error="Native lifespan shutdown failed") as native,
          cpython_server(app, "main:app") as cpython):
        assert compare_request(native, cpython, "GET", "/state") == (200, b"1")
    print("a2 lifespan: startup readiness, drained shutdown, startup refusal and shutdown failure matched")


def main():
    if sys.argv[1:2] == ["--reference"]:
        run_reference(*sys.argv[2:])
        return
    parser = argparse.ArgumentParser()
    parser.add_argument("--product", type=Path, required=True)
    parser.add_argument("--external", type=Path, required=True)
    args = parser.parse_args()
    product = args.product.resolve()
    root = product / "tcp-reference"
    root.mkdir()
    projects = {
        "inventory": INVENTORY, "cards": FIXTURES / "a8a", "products": args.external.resolve(),
    }
    for name, source in projects.items():
        shutil.copytree(source, root / name, ignore=shutil.ignore_patterns(".git", "__pycache__"))
    cards, products = reference_cases()
    check_inventory(product / "a7b.elf", root / "inventory")
    check_cards(product / "a8a.elf", root / "cards", cards)
    check_products(product / "a8b.elf", root / "products", products)
    check_a4_reviews(product, root)
    cli = product / "installed/bin/pyrustc"
    check_borrowed_transport(cli, product)
    check_holdout(cli, product)
    check_project_resolution(cli, product)
    check_reserved_namespace_roots(cli, product)
    check_function_yield_cleanup(cli, product)
    check_request_yield_cleanup(cli, product)
    check_native_lifespan(cli, product)
    hello = FIXTURES.parents[2] / "examples/hello/pyrustc.toml"
    build(cli, hello, product / "hello.elf", audit_generalized=False)
    assert subprocess.check_output([product / "hello.elf"]) == b"42\n"
    print("Installed Native CLI example: 42")


if __name__ == "__main__":
    main()
