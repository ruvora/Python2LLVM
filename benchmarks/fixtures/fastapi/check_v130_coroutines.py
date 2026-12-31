"""Qualify generated multi-frame services at the Native ABI and over real TCP."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from importlib import import_module
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from check_service_integration import compare_request, cpython_server
from check_service_product import build, refused, request, serve, service_fixture
from check_service_safety import disconnect
from oracle import asgi_response
from route_graph import service_analyzer
from service_ir import compiler_input


APP = """\
from asyncio import sleep as checkpoint
from contextlib import asynccontextmanager
from typing import AsyncIterator
from fastapi import Depends, FastAPI, HTTPException
from worker import process

audit = {"events": 0}

@asynccontextmanager
async def lifespan(app: FastAPI) -> AsyncIterator[None]:
    audit["events"] = 1
    try:
        yield
    finally:
        audit["events"] = audit["events"] * 10 + 6

app = FastAPI(openapi_url=None, lifespan=lifespan)

async def request_lease() -> AsyncIterator[int]:
    if audit["events"] > 99999:
        audit["events"] = 0
    audit["events"] = audit["events"] * 10 + 2
    try:
        yield 11
    finally:
        if audit["events"] > 99999:
            audit["events"] = 0
        audit["events"] = audit["events"] * 10 + 5

async def function_lease() -> AsyncIterator[int]:
    if audit["events"] > 99999:
        audit["events"] = 0
    audit["events"] = audit["events"] * 10 + 3
    try:
        yield 7
    finally:
        if audit["events"] > 99999:
            audit["events"] = 0
        audit["events"] = audit["events"] * 10 + 4

@app.get("/work")
async def work(
    value: int, phase: int = 0,
    request_value: int = Depends(request_lease, scope="request"),
    function_value: int = Depends(function_lease, scope="function"),
) -> int:
    saved = [value, function_value]
    if phase == 1:
        raise HTTPException(status_code=409, detail="before parent")
    await checkpoint(0)
    processed = await process(saved[0], phase)
    await checkpoint(0)
    if phase == 5:
        raise HTTPException(status_code=409, detail="after parent")
    return processed + saved[1] + request_value

@app.get("/trace")
async def trace() -> int:
    return audit["events"]
"""

WORKER = """\
from asyncio import sleep as checkpoint
from base64 import b64encode
from fastapi import HTTPException

async def leaf(value: int, phase: int) -> int:
    encoded = b64encode(b"xyz")
    if phase == 3:
        raise HTTPException(status_code=409, detail="before leaf")
    await checkpoint(0)
    if phase == 4:
        raise HTTPException(status_code=409, detail="after leaf")
    return len(encoded)

async def process(value: int, phase: int) -> int:
    saved = value * 2
    await checkpoint(0)
    if phase == 2:
        raise HTTPException(status_code=409, detail="after child")
    result = await leaf(value, phase)
    return saved + result
"""


@contextmanager
def reference_modules(root):
    sys.path.insert(0, str(root))
    try:
        yield import_module("main"), import_module("worker")
    finally:
        sys.path.pop(0)
        sys.modules.pop("main", None)
        sys.modules.pop("worker", None)


async def cancel_reference(root):
    with reference_modules(root) as (main, worker):
        async with main.lifespan(main.app):
            for stop in range(1, 5):
                main.audit["events"] = 1
                started = asyncio.Event()
                reached = 0

                async def checkpoint(_):
                    nonlocal reached
                    reached += 1
                    if reached == stop:
                        started.set()
                        await asyncio.Future()
                    await asyncio.sleep(0)

                main.checkpoint = worker.checkpoint = checkpoint
                task = asyncio.create_task(asgi_response(main.app, "GET", "/work?value=2", b"", ()))
                await asyncio.wait_for(started.wait(), timeout=3)
                assert main.audit["events"] == 123
                task.cancel()
                try:
                    await task
                except asyncio.CancelledError:
                    pass
                else:
                    raise AssertionError("CPython task swallowed cancellation")
                assert main.audit["events"] == 12345, (stop, main.audit)
        assert main.audit["events"] == 123456


def tcp_contract(executable, root):
    with serve(executable) as native, cpython_server(root, "main:app") as cpython:
        assert compare_request(native, cpython, "GET", "/trace") == (200, b"1")
        assert compare_request(native, cpython, "GET", "/work?value=2") == (200, b"26")
        assert compare_request(native, cpython, "GET", "/trace") == (200, b"12345")
        for phase in range(1, 6):
            assert compare_request(native, cpython, "GET", f"/work?value=2&phase={phase}")[0] == 409
        assert compare_request(native, cpython, "GET", "/work?value=bad")[0] == 422
        assert compare_request(native, cpython, "GET", "/trace")[0] == 200
        with ThreadPoolExecutor(max_workers=8) as pool:
            def result(value):
                return compare_request(native, cpython, "GET", f"/work?value={value}")

            assert list(pool.map(result, range(16))) == [
                (200, str(2 * value + 22).encode()) for value in range(16)
            ]
        for _ in range(16):
            disconnect(native, b"GET /work?value=22 HTTP/1.1\r\nHost: testserver\r\n"
                               b"Connection: close\r\n\r\n")
        assert request(native, "GET", "/work?value=2", 200) == 26
        assert request(native, "GET", "/trace", 200) % 100 == 45
    print("Native/CPython real TCP: 26 comparisons including 16 concurrent requests, plus reset and recovery")


def generated_abi(compiler, host, root, work):
    analyzer, graph = service_analyzer(root, "main", "app")
    plan = json.dumps(compiler_input(graph, analyzer)).encode()
    harness = Path(__file__).with_name("coroutine_abi_probe.c")
    for opt in ("-O0", "-O2"):
        stage = work / opt[1:]
        stage.mkdir()
        subprocess.run([compiler, "emit-service", stage, opt, "--asan"], input=plan, check=True)
        objects = sorted(stage.glob("*.o"))
        if opt == "-O2":
            service = stage / "sanitized-service"
            subprocess.run([
                "cc", "-no-pie", "-fsanitize=address,undefined", "-Wl,--gc-sections",
                *objects, host, "-ldl", "-lpthread", "-lm", "-o", service,
            ], check=True)
            tcp_contract(service, root)
        subprocess.run([
            "objcopy", "--redefine-sym", "malloc=probe_malloc",
            "--redefine-sym", "calloc=probe_calloc",
            "--redefine-sym", "realloc=probe_realloc", stage / "route-0.o",
        ], check=True)
        output = stage / "probe"
        subprocess.run([
            "cc", "-no-pie", "-fsanitize=address,undefined", "-Wl,--gc-sections",
            harness, *objects, host, "-ldl", "-lpthread", "-lm", "-o", output,
        ], check=True)
        symbols = subprocess.check_output(["nm", "-u", stage / "route-0.o"], text=True)
        assert "__asan_report_" in symbols, symbols
        subprocess.run([output], check=True, timeout=15)
    print("ASan/UBSan/LeakSanitizer: generated coroutine ABI at O0 and O2")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--product", required=True, type=Path)
    args = parser.parse_args()
    os.environ.update(ASAN_OPTIONS="detect_leaks=1:halt_on_error=1",
                      UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1")
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        source, project = service_fixture(work / "coroutines", APP)
        worker = project.parent / "worker.py"
        worker.write_text(WORKER, encoding="utf-8")
        cli = args.product / "installed/bin/pyrustc"
        output = work / "coroutines.elf"
        build(cli, project, output)
        tcp_contract(output, project.parent)
        asyncio.run(cancel_reference(project.parent))
        print("CPython task cancellation: four checkpoints, function/request cleanup and lifespan order")
        generated_abi(args.compiler, args.host, project.parent, work)

        worker.write_text(WORKER.replace("await checkpoint(0)", "await checkpoint(0, result=1)", 1))
        refused(cli, project, output, "asyncio.sleep requires 1 positional arguments", source_name="worker.py")
        worker.write_text(WORKER, encoding="utf-8")
        source.write_text(APP.replace("saved = [value, function_value]",
                                      'saved = [audit["events"], function_value]'), encoding="utf-8")
        refused(cli, project, output, "cannot borrow shared service state")
        source.write_text(APP, encoding="utf-8")
        project.write_text(project.read_text().replace('"preserve"', '"sequential"'))
        refused(cli, project, output, "cannot share sequential state")



if __name__ == "__main__":
    main()
