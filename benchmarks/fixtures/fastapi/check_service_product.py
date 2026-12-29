"""Build and run the three Native apps through the installed public CLI."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import http.client
import json
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from check_model_schema import INVENTORY
from check_route_graph import FIXTURES
from oracle import asgi_response


CHECKPOINT_APP = """
from asyncio import sleep as checkpoint
from fastapi import FastAPI
from pydantic import BaseModel

app = FastAPI(openapi_url=None)

class Payload(BaseModel):
    label: str
    count: int

@app.post("/wait")
async def wait(payload: Payload) -> int:
    await checkpoint(0)
    await checkpoint(0)
    return payload.count + len(payload.label)

@app.get("/quick")
async def quick() -> int:
    return 7

@app.get("/invalid-response", response_model=Payload)
async def invalid_response():
    return {"label": "missing count"}
""".lstrip()

DEPENDENCY_ORDER_APP = """
from typing import Annotated
from fastapi import Depends, FastAPI, HTTPException, Request
from pydantic import BaseModel

app = FastAPI(openapi_url=None)
app.state.counter = {"n": 0}

class Payload(BaseModel):
    amount: int

async def tick(request: Request) -> int:
    state = request.app.state.counter
    state["n"] = state["n"] + 1
    return state["n"]

async def nested(value: Annotated[int, Depends(tick)]) -> int:
    return value

async def conflict() -> int:
    raise HTTPException(status_code=409, detail="dependency stopped")

@app.post("/probe")
async def probe(n: int, payload: Payload, first: Annotated[int, Depends(nested)],
                fresh: Annotated[int, Depends(tick, use_cache=False)],
                again: Annotated[int, Depends(tick)]) -> int:
    return n + payload.amount + first + fresh + again

@app.get("/conflict")
async def blocked(n: int, value: Annotated[int, Depends(conflict)]) -> int:
    return n + value

@app.get("/count")
async def count(request: Request) -> int:
    return request.app.state.counter["n"]
""".lstrip()

ROUTING_APP = """
from typing import Annotated
from fastapi import FastAPI, Path

app = FastAPI()

@app.get("/item/{item_id:int}")
def item(item_id: Annotated[int, Path(strict=True, ge=10)]) -> int:
    return item_id

@app.get("/text/{label:str}")
def text(label: str) -> str:
    return label

@app.get("/health")
def health() -> int:
    return 1

@app.get("/{slug}")
def dynamic(slug: str) -> str:
    return slug

@app.post("/{slug}")
def post(slug: str) -> str:
    return slug
""".lstrip()

STARTUP_APP = """
from fastapi import FastAPI
from pydantic import BaseModel, Field

class Counter(BaseModel):
    count: int = Field(ge=1)

app = FastAPI(openapi_url=None)
app.state.counter = Counter(count=1)

@app.get("/health")
def health() -> int:
    return 1
""".lstrip()

JSON_HEADERS = ((b"content-type", b"application/json"),)


def service_fixture(app, content):
    app.mkdir()
    source = app / "main.py"
    source.write_text(content, encoding="utf-8")
    template = (FIXTURES / "a8b.pyrustc.toml").read_text()
    project = app / "pyrustc.toml"
    project.write_text(template.replace("product-catalog", app.name)
                       .replace('"sequential"', '"preserve"'))
    return source, project


def checkpoint_fixture(app):
    return service_fixture(app, CHECKPOINT_APP)


def import_reference(source):
    from importlib.util import module_from_spec, spec_from_file_location

    spec = spec_from_file_location(source.parent.name.replace("-", "_"), source)
    reference = module_from_spec(spec)
    sys.modules[spec.name] = reference
    spec.loader.exec_module(reference)
    return reference


def assert_tcp_reference(port, app, method, path, body=b""):
    status, headers, expected = asyncio.run(asgi_response(app, method, path, body, JSON_HEADERS))
    actual_status, actual_headers, wire = tcp_request(port, method, path, body)
    expected_headers = {key.decode(): value.decode() for key, value in headers}
    for name in ("content-type", "location", "allow"):
        assert actual_headers.get(name) == expected_headers.get(name), (path, name, actual_headers, expected_headers)
    assert (actual_status, wire) == (status, expected), (path, actual_status, wire, status, expected)
    return actual_status, wire


def tcp_request(port, method, target, body):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        connection.request(method, target, body=body, headers={
            "Host": "testserver", "Content-Type": "application/json", "Connection": "close",
        })
        response = connection.getresponse()
        headers = {key.lower(): value for key, value in response.getheaders()}
        return response.status, headers, response.read()
    finally:
        connection.close()


@contextmanager
def serve(executable):
    with tempfile.TemporaryFile() as log, subprocess.Popen(
        [str(executable), "--listen", "127.0.0.1:0"], stdout=subprocess.DEVNULL, stderr=log,
    ) as process:
        try:
            for _ in range(400):
                log.seek(0)
                for line in log.read().decode().splitlines():
                    if line.startswith("Python2LLVM service listening "):
                        yield int(line.rsplit(":", 1)[1])
                        return
                if process.poll() is not None:
                    break
                time.sleep(0.025)
            log.seek(0)
            raise AssertionError(log.read().decode())
        finally:
            if process.poll() is None:
                process.terminate()
            status = process.wait(timeout=10)
            log.seek(0)
            assert status == 0, (status, log.read().decode())


def request(port, method, target, status, body=b""):
    observed, headers, wire = tcp_request(port, method, target, body)
    assert observed == status, (method, target, observed, headers, wire)
    return json.loads(wire) if wire else None


def build(cli, project, output, *, audit_generalized=True):
    subprocess.run([cli, "check", "--project", project], check=True)
    with tempfile.TemporaryDirectory() as temporary:
        trace = Path(temporary) / "execve"
        subprocess.run(["strace", "-f", "-s", "4096", "-e", "trace=execve,openat", "-o", trace,
                        cli, "build", "--project", project, "-o", output], check=True)
        lines = trace.read_text().splitlines()
        assert not any('execve("' in line and any(f'/{name}"' in line for name in ("rustc", "cargo"))
                       for line in lines), "app build invoked the Rust toolchain"
        assert not any('.rs"' in line and any(mode in line for mode in ("O_CREAT", "O_WRONLY", "O_RDWR"))
                       for line in lines), "app build emitted Rust source"
        if audit_generalized:
            payload = cli.resolve().parent
            engine = payload / "bin/pyrustc-native"
            archive = payload / "service/generalized.a"
            assert any(f'execve("{engine}"' in line and '"emit-service"' in line
                       for line in lines), "app build bypassed generalized LLVM emission"
            assert any(f'"{archive}"' in line and "execve(" in line
                       for line in lines), "app link did not use the installed common host"
            assert not any(any(path in line for path in (
                "service/scripts/", "service/composed.a", "service/inventory.a",
            )) for line in lines), "app build used a legacy adapter"
            assert not any('.ll"' in line for line in lines), "app build used an LLVM IR file"
            for line in lines:
                tool = re.search(r'execve\("([^"]*/(?:llvm-as|llvm-link|llc|opt)(?:-\d+)?)"', line)
                if tool:
                    assert f'["{tool[1]}", "--version"]' in line, (
                        "app build passed through external LLVM postprocessing", line,
                    )
    dynamic = subprocess.check_output(["readelf", "-d", output], text=True)
    assert "RUNPATH" not in dynamic and "RPATH" not in dynamic, dynamic
    assert not any(library in dynamic.lower() for library in ("libpython", "libllvm", "libstd-")), dynamic


def check_checkpoints(cli, work):
    source, project = checkpoint_fixture(work / "checkpoints")
    output = work / "checkpoints.elf"
    build(cli, project, output)

    from importlib.util import module_from_spec, spec_from_file_location
    spec = spec_from_file_location("checkpoint_oracle", source)
    reference = module_from_spec(spec)
    sys.modules[spec.name] = reference
    spec.loader.exec_module(reference)
    cases = [
        ("POST", "/wait", '{"label":"한글","count":11}'.encode()),
        ("POST", "/wait", b'{"label":"missing count"}'),
        ("GET", "/quick", b""),
        ("GET", "/invalid-response", b""),
    ]

    from fastapi.exceptions import ResponseValidationError

    async def reference_response(scope, receive, send):
        try:
            await reference.app(scope, receive, send)
        except ResponseValidationError as error:
            assert [issue["type"] for issue in error.errors()] == ["missing"]

    expected = [
        asyncio.run(asgi_response(reference_response, method, path, body, JSON_HEADERS))
        for method, path, body in cases
    ]
    with serve(output) as port, ThreadPoolExecutor(max_workers=3) as workers:
        pending = [workers.submit(tcp_request, port, *case) for case in cases]
        for job, (status, headers, body) in zip(pending, expected):
            actual_status, actual_headers, wire = job.result()
            wanted = dict(headers).get(b"content-type", b"").decode()
            assert (actual_status, actual_headers.get("content-type"), wire) == (status, wanted, body)

    # An await after Native value creation must be refused with a source location.
    previous = output.read_bytes()
    source.write_text(CHECKPOINT_APP.replace(
        "    await checkpoint(0)\n    return payload.count + len(payload.label)",
        "    saved = payload.count\n    await checkpoint(0)\n    return saved + len(payload.label)",
    ))
    refusal = subprocess.run([cli, "build", "--project", project, "-o", output],
                             capture_output=True, text=True, check=False)
    assert refusal.returncode == 1 and "main.py:" in refusal.stderr, refusal
    assert "leading asyncio.sleep(0)" in refusal.stderr, refusal
    assert output.read_bytes() == previous


def refused(cli, project, output, diagnostic, *, source_name="main.py"):
    previous = output.read_bytes()
    for command in ([cli, "check", "--project", project], [cli, "build", "--project", project, "-o", output]):
        result = subprocess.run(command, capture_output=True, text=True, check=False)
        assert result.returncode == 1, result
        assert re.search(rf"{re.escape(source_name)}:\d+:\d+:", result.stderr), result.stderr
        assert diagnostic in result.stderr, result.stderr
        assert output.read_bytes() == previous


def check_dependency_order(cli, work):
    source, project = service_fixture(work / "dependency-order", DEPENDENCY_ORDER_APP)
    reference = import_reference(source).app
    output = work / "dependency-order.elf"
    build(cli, project, output)
    with serve(output) as port:
        dependency_order_requests(port, reference)


def dependency_order_requests(port, reference, *, compare=assert_tcp_reference):
    assert compare(port, reference, "POST", "/probe?n=bad", b'{"amount":1}')[0] == 422
    assert compare(port, reference, "GET", "/count") == (200, b"2")
    assert compare(port, reference, "POST", "/probe?n=1", b'{"amount":null}')[0] == 422
    assert compare(port, reference, "GET", "/count") == (200, b"4")
    assert compare(port, reference, "POST", "/probe?n=bad", b'{"amount":')[0] == 422
    assert compare(port, reference, "GET", "/count") == (200, b"4")
    assert compare(port, reference, "GET", "/conflict?n=bad")[0] == 409
    assert compare(port, reference, "POST", "/probe?n=1", b'{"amount":2}') == (200, b"19")
    assert compare(port, reference, "GET", "/count") == (200, b"6")


def check_routing(cli, work):
    source, project = service_fixture(work / "converter-routing", ROUTING_APP)
    reference = import_reference(source).app
    output = work / "converter-routing.elf"
    build(cli, project, output)
    with serve(output) as port:
        for path in ("/item/12", "/item/4", "/item/no", "/item/-12", "/item/%31%32", "/text/a%20b", "/health"):
            assert_tcp_reference(port, reference, "GET", path)
        assert tcp_request(port, "GET", "/item/9223372036854775808", b"")[0] == 400
        status, _, wire = tcp_request(port, "GET", "/docs", b"")
        assert (status, wire) == (404, b'{"detail":"Not Found"}')
        assert tcp_request(port, "HEAD", "/docs", b"")[0] == 404
        assert_tcp_reference(port, reference, "POST", "/docs")
        status, headers, _ = tcp_request(port, "PATCH", "/docs", b"")
        assert status == 405 and set(headers["allow"].split(", ")) == {"GET", "HEAD"}
        assert_tcp_reference(port, reference, "GET", "/other")
    source.write_text(ROUTING_APP.replace("/item/{item_id:int}", "/item/x-{item_id:int}"))
    refused(cli, project, output, "must occupy a full path segment")
    source.write_text(ROUTING_APP.replace("/item/{item_id:int}", "/item/{item_id:float}"))
    refused(cli, project, output, "unsupported parameter declaration")


def check_unused_startup(cli, work):
    from pydantic import ValidationError

    source, project = service_fixture(work / "unused-startup", STARTUP_APP)
    output = work / "unused-startup.elf"
    build(cli, project, output)
    symbols = subprocess.check_output(["nm", output], text=True)
    assert "pyr_service_application_new_0" in symbols
    with serve(output) as port:
        assert_tcp_reference(port, import_reference(source).app, "GET", "/health")
    variants = [
        STARTUP_APP.replace("Counter(count=1)", "Counter(count=0)"),
        STARTUP_APP.replace("app.state.counter = Counter(count=1)", "unused = Counter(count=0)"),
        STARTUP_APP.replace("app = FastAPI(openapi_url=None)\napp.state.counter = Counter(count=1)", """
def create():
    selected = FastAPI(openapi_url=None)
    selected.state.counter = Counter(count=0)
    selected.state.other = Counter(count=1)
    return selected
app = create()
""".strip()),
    ]
    for content in variants:
        source.write_text(content, encoding="utf-8")
        # Each source replaces the same file, so compile its bytes directly.
        try:
            exec(compile(content, str(source), "exec"), {"__name__": "__startup_reference__"})
        except ValidationError as error:
            assert error.errors()[0]["type"] == "greater_than_equal"
        else:
            raise AssertionError("CPython accepted an invalid startup model")
        refused(cli, project, output, "invalid model state initializer")


def check_project_resolution(cli, work):
    app = work / "namespace-service"
    package = app / "sample" / "api"
    package.mkdir(parents=True)
    source = package / "main.py"
    source.write_text("""\
from fastapi import APIRouter, FastAPI
from .labels import PUBLIC as tags

app = FastAPI(openapi_url=None)
router = APIRouter(tags=tags)

@router.get("/health", tags=tags)
def health() -> int:
    return 1

app.include_router(router, prefix="/v1", tags=tags)
""", encoding="utf-8")
    labels = package / "labels.py"
    labels.write_text('PUBLIC = ["example"]\n', encoding="utf-8")
    project = app / "pyrustc.toml"
    project.write_text(
        (FIXTURES / "v120-a0/pyrustc.toml").read_text(encoding="utf-8")
        .replace('"hello-fastapi"', '"namespace-service"')
        .replace('"main:app"', '"sample.api.main:app"'),
        encoding="utf-8",
    )
    output = work / "namespace-service.elf"
    build(cli, project, output)
    with serve(output) as port:
        status, _, wire = tcp_request(port, "GET", "/v1/health", b"")
        assert (status, wire) == (200, b"1")
    labels.write_text('import missing_package\nPUBLIC = ["example"]\n', encoding="utf-8")
    refused(cli, project, output,
            "unsupported or unresolved import 'missing_package'\n"
            "  imported 'sample.api.labels' at sample/api/main.py:2:1",
            source_name="sample/api/labels.py")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--external", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    args = parser.parse_args()
    work = args.work.resolve()
    repo = FIXTURES.parents[2]
    packaging = repo / "tools" / "packaging"
    bundle = work / "bundle"
    subprocess.run([
        sys.executable, packaging / "make-bundle.py", "--out", bundle,
        "--engine", args.compiler.resolve(), "--llvm", "/usr/lib/llvm-19/lib/libLLVM.so.19.1",
        "--generalized-service-host", args.host.resolve(), "--version", "v1.1.0-a5-preview",
    ], check=True)
    prefix = work / "installed"
    subprocess.run([bundle / "install.sh", "--prefix", prefix], check=True)
    cli = prefix / "bin/pyrustc"
    destinations = {"a7b": INVENTORY, "a8a": FIXTURES / "a8a", "a8b": args.external.resolve()}
    for name, source in destinations.items():
        app = work / name
        shutil.copytree(source, app, ignore=shutil.ignore_patterns(".git", "__pycache__"))
        project = app / "pyrustc.toml"
        if name == "a8b":
            shutil.copyfile(FIXTURES / "a8b.pyrustc.toml", project)
        build(cli, project, work / f"{name}.elf")

    reservation = b'{"sku":"notebook","units":2}'
    with serve(work / "a7b.elf") as port:
        with ThreadPoolExecutor(max_workers=3) as workers:
            pending = [workers.submit(tcp_request, port, "POST", "/reservations", reservation) for _ in range(3)]
            statuses = sorted(item.result()[0] for item in pending)
        assert statuses == [201, 201, 409], statuses
        assert request(port, "GET", "/stock/notebook", 200) == {"sku": "notebook", "available": 1}

    path = "/api/v1/cards/example"
    with serve(work / "a8a.elf") as port:
        request(port, "POST", path, 201, b'{"details":{"label":"Before"}}')
        assert request(port, "GET", path, 200)["label"] == "Before"
        request(port, "PUT", path, 200, b'{"details":{"label":"After"},"count":7}')
        assert request(port, "GET", path, 200) == {"key": "example", "label": "After", "count": 7}
        assert request(port, "DELETE", path, 204) is None
        request(port, "GET", path, 404)
        request(port, "POST", path, 201, b'{"details":{"label":"Concurrent"}}')
        with ThreadPoolExecutor(max_workers=2) as workers:
            put = workers.submit(tcp_request, port, "PUT", path, b'{"details":{"label":"Replacement"}}')
            delete = workers.submit(tcp_request, port, "DELETE", path, b"")
            assert put.result()[0] in (200, 404)
            assert delete.result()[0] == 204
        request(port, "GET", path, 404)
        status, headers, wire = tcp_request(port, "PATCH", path, b"")
        assert (status, headers.get("allow"), json.loads(wire)) == (405, "POST", {"detail": "Method Not Allowed"})
        status, headers, wire = tcp_request(port, "GET", "/api/v1/cards/summary/?q=x", b"")
        assert (status, headers.get("location"), wire) == (307, "http://testserver/api/v1/cards/summary?q=x", b"")
    project = work / "a8a/pyrustc.toml"
    project.write_text(project.read_text().replace('concurrency = "sequential"', 'concurrency = "preserve"'))
    output = work / "a8a.elf"
    previous = output.read_bytes()
    refusal = subprocess.run([cli, "build", "--project", project, "-o", output],
                             capture_output=True, text=True, check=False)
    assert refusal.returncode == 1 and "sync_equivalence" in refusal.stderr, refusal
    assert output.read_bytes() == previous

    with serve(work / "a8b.elf") as port:
        assert request(port, "GET", "/", 200) == "Hello world"
        assert request(port, "GET", "/products/999", 200) == {"error": "Product not found"}
        item = {"id": 37, "name": "Notebook", "description": "Lined", "price": 3.25, "quantity": 9}
        request(port, "POST", "/products/", 200, json.dumps(item).encode())
        assert request(port, "GET", "/products/37", 200) == item
        assert request(port, "GET", "/products/", 200)[-1] == item
        # Exercise direct serialization and string escaping through the installed ELF.
        products = request(port, "GET", "/products/", 200)
        for product_id, price in enumerate((-0.0, 0.0001, 0.00001, 1e15, 1e16), start=40):
            description = 'a' * (product_id - 25) + 'é한글 "quoted"\n\\' + 'b' * 32
            product = {**item, "id": product_id, "price": price, "description": description}
            expected = json.dumps(product, ensure_ascii=False, separators=(",", ":")).encode()
            request(port, "POST", "/products/", 200, expected)
            status, _, wire = tcp_request(port, "GET", f"/products/{product_id}", b"")
            assert (status, wire) == (200, expected), (status, wire, expected)
            products.append(product)
        status, _, wire = tcp_request(port, "GET", "/products/", b"")
        expected = json.dumps(products, ensure_ascii=False, separators=(",", ":")).encode()
        assert (status, wire) == (200, expected), (status, wire, expected)
    source = work / "a8b/main.py"
    source.write_text(source.read_text().replace('return "Hello world"', 'return "Compiled catalog"'))
    build(cli, work / "a8b/pyrustc.toml", work / "a8b-modified.elf")
    with serve(work / "a8b-modified.elf") as port:
        assert request(port, "GET", "/", 200) == "Compiled catalog"

    check_checkpoints(cli, work)
    check_dependency_order(cli, work)
    check_routing(cli, work)
    check_unused_startup(cli, work)
    check_project_resolution(cli, work)
    print("a4 review regressions: dependency effects on 422, route converters and reservations, unused model startup")
    print("Installed CLI and standalone ELF: three services and a two-checkpoint fixture passed")


if __name__ == "__main__":
    main()
