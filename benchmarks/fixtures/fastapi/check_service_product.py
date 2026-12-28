"""Build and run the three Native apps through the installed public CLI."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import http.client
import json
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

JSON_HEADERS = ((b"content-type", b"application/json"),)


def checkpoint_fixture(app):
    app.mkdir()
    source = app / "main.py"
    source.write_text(CHECKPOINT_APP)
    template = (FIXTURES / "a8b.pyrustc.toml").read_text()
    project = app / "pyrustc.toml"
    project.write_text(template.replace("product-catalog", "checkpoint-fixture")
                       .replace('"sequential"', '"preserve"'))
    return source, project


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


def build(cli, project, output):
    subprocess.run([cli, "check", "--project", project], check=True)
    with tempfile.TemporaryDirectory() as temporary:
        trace = Path(temporary) / "execve"
        subprocess.run(["strace", "-f", "-e", "trace=execve,openat", "-o", trace,
                        cli, "build", "--project", project, "-o", output], check=True)
        lines = trace.read_text().splitlines()
        assert not any('execve("' in line and any(f'/{name}"' in line for name in ("rustc", "cargo"))
                       for line in lines), "app build invoked the Rust toolchain"
        assert not any('.rs"' in line and any(mode in line for mode in ("O_CREAT", "O_WRONLY"))
                       for line in lines), "app build emitted Rust source"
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
        "--generalized-service-host", args.host.resolve(), "--version", "v1.1.0-a4-preview",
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
    source = work / "a8b/main.py"
    source.write_text(source.read_text().replace('return "Hello world"', 'return "Compiled catalog"'))
    build(cli, work / "a8b/pyrustc.toml", work / "a8b-modified.elf")
    with serve(work / "a8b-modified.elf") as port:
        assert request(port, "GET", "/", 200) == "Compiled catalog"

    check_checkpoints(cli, work)
    print("Installed CLI and standalone ELF: three services and a two-checkpoint fixture passed")


if __name__ == "__main__":
    main()
