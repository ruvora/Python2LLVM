"""Run the generated ELF and instrumented support objects through TCP."""

import argparse
from http.client import HTTPResponse
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile

from check_model_schema import INVENTORY
from check_route_graph import FIXTURES
from check_service_product import (
    DEPENDENCY_ORDER_APP, STARTUP_APP, checkpoint_fixture, dependency_order_requests,
    import_reference, request, serve, service_fixture, tcp_request,
)
from route_graph import service_analyzer
from service_ir import compiler_input


def build(compiler, host, source, module, entry, concurrency, output, *,
          fault_output=None, fail_list_growth=False, fault_route=None, fault_after=0, postgresql=None,
          dotenv_disabled=False):
    analyzer, graph = service_analyzer(source, module, entry, postgresql=postgresql,
                                       dotenv_disabled=dotenv_disabled)
    plan = compiler_input(graph, analyzer, concurrency=concurrency)
    with tempfile.TemporaryDirectory() as place:
        stage = Path(place)
        subprocess.run([compiler, "emit-service", stage, "-O2", "--asan"],
                       input=json.dumps(plan).encode(), check=True)
        has_c_support = any(stage.glob("support-*.o"))
        subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", "-Wl,--gc-sections",
                        *sorted(stage.glob("*.o")), host, "-ldl", "-lpthread", "-lm", "-o", output],
                       check=True)
        if fault_output is not None:
            link_allocation_failure(stage, host, fault_output, fail_list_growth=fail_list_growth,
                                    fault_route=fault_route, fault_after=fault_after)
    symbols = subprocess.check_output(["nm", "-u", output], text=True)
    assert "__asan_report_" in symbols, symbols
    # LLVM-generated code uses ASan. UBSan handlers are emitted by the C
    # support objects when the generated service needs those helpers.
    if has_c_support:
        assert "__ubsan_handle_" in symbols, symbols


def link_allocation_failure(stage, host, output, *, fail_list_growth, fault_route=None, fault_after=0):
    # Rewrite only the generated guest's calls. The Rust host, binder,
    # interpreter and sanitizer retain their ordinary allocators.
    objects = sorted(stage.glob("*.o"))
    hook = stage / "allocation-failure.c"
    if fail_list_growth:
        encoder = stage / "support-json-output.o"
        assert encoder in objects
        subprocess.run(["objcopy", "--redefine-sym", "realloc=service_test_realloc", encoder], check=True)
        hook.write_text("""
#include <stdlib.h>

void *service_test_realloc(void *value, size_t size) {
    static int pending = 1;
    if (value != NULL && pending) {
        pending = 0;
        return NULL;
    }
    return realloc(value, size);
}
""")
    else:
        guests = objects if fault_route is None else [stage / f"route-{fault_route}.o"]
        for guest in guests:
            subprocess.run([
                "objcopy", "--redefine-sym", "malloc=service_test_malloc",
                "--redefine-sym", "calloc=service_test_calloc",
                "--redefine-sym", "realloc=service_test_realloc", guest,
            ], check=True)
        hook.write_text("""
#include <stdlib.h>

static int fail(void) {
    static unsigned remaining = SERVICE_FAIL_AFTER + 1;
    return remaining != 0 && --remaining == 0;
}

void *service_test_malloc(size_t size) {
    return fail() ? NULL : malloc(size);
}
void *service_test_calloc(size_t count, size_t size) {
    return fail() ? NULL : calloc(count, size);
}
void *service_test_realloc(void *value, size_t size) {
    return fail() ? NULL : realloc(value, size);
}
""")
    subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", "-Wl,--gc-sections",
                    f"-DSERVICE_FAIL_AFTER={fault_after}",
                    hook, *objects, host, "-ldl", "-lpthread", "-lm", "-o", output],
                   check=True)


def disconnect(port, request_bytes, *, wait_for_head=False):
    with socket.create_connection(("127.0.0.1", port), timeout=3) as peer:
        peer.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
        peer.sendall(request_bytes)
        if wait_for_head:
            head = b""
            while b"\r\n\r\n" not in head:
                data = peer.recv(256)
                assert data, head
                head += data
            assert head.startswith(b"HTTP/1.1 200 "), head
        peer.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))


def check_yield_safety(compiler, host, target, scope):
    app = target / f"{scope}-yield"
    fixture = """\
from typing import AsyncIterator
from fastapi import Depends, FastAPI, Request
from pydantic import BaseModel

app = FastAPI(openapi_url=None)
marks = {"enter": 0, "exit": 0}

class Payload(BaseModel):
    count: int

history: list[Payload] = [Payload(count=0)]

async def lease() -> AsyncIterator[int]:
    marks["enter"] = marks["enter"] + 1
    try:
        yield 1
    finally:
        marks["exit"] = marks["exit"] + 1

@app.get("/marks/{key}")
async def report(key: str) -> int:
    return marks[key]

@app.get("/allocated")
async def allocated(n: int, token: int = Depends(lease, scope="SCOPE")) -> int:
    owned = Payload(count=n)
    history.append(owned)
    return owned.count + token
"""
    if scope == "request":
        fixture += """
async def contextual(request: Request) -> AsyncIterator[int]:
    request.state.count = 11
    try:
        yield 3
    finally:
        value = getattr(request.state, "count", 0)
        if value == 11:
            marks["exit"] = marks["exit"] + 1

@app.get("/contextual")
async def contextual_response(token: int = Depends(contextual)) -> str:
    if token == 3:
        return "owned body"
    return "invalid"
"""
    service_fixture(app, fixture.replace("SCOPE", scope))
    output = target / f"{scope}-yield.elf"
    cases = [(0, 0), (1, 1)] if scope == "request" else [(0, 1)]
    for fault_after, failed_acquisitions in cases:
        injected = target / f"{scope}-yield-allocation-failure-{fault_after}.elf"
        build(compiler, host, app, "main", "app", "preserve", output,
              fault_output=injected, fault_route=1, fault_after=fault_after)
        with serve(injected) as port:
            def marks():
                return [request(port, "GET", f"/marks/{key}", 200) for key in ("enter", "exit")]

            path = "/allocated?n=7"
            status, _, _ = tcp_request(port, "GET", path, b"")
            assert (status, marks()) == (500, [failed_acquisitions] * 2)
            assert request(port, "GET", path, 200) == 8
            assert marks() == [failed_acquisitions + 1] * 2
            disconnect(port, b"GET /allocated?n=9 HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n\r\n",
                       wait_for_head=True)
            assert marks() == [failed_acquisitions + 2] * 2
    if scope == "request":
        with serve(output) as port:
            assert request(port, "GET", "/contextual", 200) == "owned body"
            assert request(port, "GET", "/marks/exit", 200) == 1
    print(f"a2 {scope} cleanup: {len(cases)} allocation failure paths, recovery, and peer reset")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--external", required=True, type=Path)
    args = parser.parse_args()
    os.environ["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
    os.environ["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory)
        build(args.compiler, args.host, INVENTORY, "app", "create_app", "preserve", target / "a7b")
        with serve(target / "a7b") as port:
            disconnect(port, b"POST /reservations HTTP/1.1\r\nHost: testserver\r\n"
                       b"Content-Type: application/json\r\nContent-Length: 4096\r\n\r\n{")
            assert request(port, "GET", "/stock/notebook", 200)["available"] == 5
            request(port, "POST", "/reservations", 422, b'{"sku":"notebook","units":0}')
            request(port, "POST", "/reservations", 201, b'{"sku":"notebook","units":5}')
            request(port, "POST", "/reservations", 409, b'{"sku":"notebook","units":1}')

        build(args.compiler, args.host, FIXTURES / "a8a", "main", "create_catalog", "sequential", target / "a8a")
        with serve(target / "a8a") as port:
            path = "/api/v1/cards/test"
            request(port, "POST", path, 201, b'{"details":{"label":"Fixture"},"tags":["1","2"]}')
            request(port, "GET", path, 200)
            request(port, "PUT", path, 200, b'{"details":{"label":"Changed"}}')
            request(port, "DELETE", path, 204)
            request(port, "GET", path, 404)

        build(args.compiler, args.host, args.external.resolve(), "main", "app", "sequential", target / "a8b",
              fault_output=target / "a8b-growth-failure", fail_list_growth=True)
        with serve(target / "a8b") as port:
            item = {"id": 91, "name": "Large", "description": "x" * (1 << 19), "price": 0.99, "quantity": 2}
            content = json.dumps(item).encode()
            post = (b"POST /products/ HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n"
                    b"Content-Type: application/json\r\n"
                    + f"Content-Length: {len(content)}\r\n\r\n".encode() + content)
            disconnect(port, post, wait_for_head=True)
            # A peer reset after the response head must not undo the committed append.
            assert request(port, "GET", "/products/91", 200) == item
            with socket.socket() as slow:
                slow.settimeout(5)
                slow.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8192)
                slow.connect(("127.0.0.1", port))
                slow.sendall(b"GET /products/ HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n\r\n")
                with HTTPResponse(slow) as response:
                    response.begin()
                    assert response.status == 200
                    prefix = response.read(1024)
                    assert len(prefix) == 1024
                    assert request(port, "GET", "/", 200) == "Hello world"
                    assert json.loads(prefix + response.read())[-1] == item
        with serve(target / "a8b-growth-failure") as port:
            item = {"id": 99, "name": "Growth", "description": "x" * 4096, "price": 0.99, "quantity": 2}
            request(port, "POST", "/products/", 200, json.dumps(item).encode())
            status, headers, wire = tcp_request(port, "GET", "/products/", b"")
            assert (status, headers.get("content-type"), wire) == (
                500, "text/plain; charset=utf-8", b"Internal Server Error",
            )
            assert request(port, "GET", "/products/", 200)[-1] == item
        checkpoint_fixture(target / "checkpoints")
        build(args.compiler, args.host, target / "checkpoints", "main", "app", "preserve",
              target / "wait", fault_output=target / "wait-allocation-failure")
        with serve(target / "wait-allocation-failure") as port:
            valid = b'{"label":"waiting","count":7}'
            status, headers, wire = tcp_request(port, "POST", "/wait", valid)
            assert (status, headers.get("content-type"), wire) == (
                500, "text/plain; charset=utf-8", b"Internal Server Error",
            )
            assert request(port, "POST", "/wait", 200, valid) == 14

        with serve(target / "wait") as port:
            body = json.dumps({"label": "waiting", "count": 7}).encode()
            head = (b"POST /wait HTTP/1.1\r\nHost: testserver\r\nContent-Type: application/json\r\n"
                    + f"Content-Length: {len(body)}\r\n\r\n".encode())
            for _ in range(16):
                disconnect(port, head + body)
            assert request(port, "GET", "/quick", 200) == 7
            assert request(port, "POST", "/wait", 200, body) == 14

        source, _ = service_fixture(target / "dependency-order", DEPENDENCY_ORDER_APP)
        build(args.compiler, args.host, source.parent, "main", "app", "preserve", target / "dependencies")
        with serve(target / "dependencies") as port:
            dependency_order_requests(port, import_reference(source).app)

        for scope in ("function", "request"):
            check_yield_safety(args.compiler, args.host, target, scope)

        source, _ = service_fixture(target / "unused-startup", STARTUP_APP)
        build(args.compiler, args.host, source.parent, "main", "app", "preserve",
              target / "unused", fault_output=target / "unused-alloc-failure")
        with serve(target / "unused") as port:
            assert request(port, "GET", "/health", 200) == 1
        failed = subprocess.run([target / "unused-alloc-failure", "--listen", "127.0.0.1:0"],
                                capture_output=True, text=True, timeout=5)
        assert failed.returncode == 3 and "state initialization failed (8)" in failed.stderr, failed
        assert "listening" not in failed.stderr and "Sanitizer" not in failed.stderr, failed
    print("ASan/UBSan/LeakSanitizer: standalone apps, checkpoints, validation-order cleanup and unused startup rollback")


if __name__ == "__main__":
    main()
