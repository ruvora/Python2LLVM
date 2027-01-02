"""Compare bounded asynchronous service operations over actual TCP."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import errno
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
from threading import Event
import time
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import build, request, serve, service_fixture, tcp_request
from check_service_safety import build as build_sanitized
from check_v120_adoption import digest, invoke


ROOT = Path(__file__).resolve().parents[3]
SDK = ROOT / "examples/sdk/async-io"
PAYLOAD = b"0123456789abcdef" * 1024
APP = """\
from asyncio import sleep as checkpoint
from typing import AsyncIterator
from fastapi import Depends, FastAPI
from pyrustc_io import sleep, tcp_exchange as exchange

app = FastAPI(openapi_url=None)
events = {"count": 0}

async def lease() -> AsyncIterator[int]:
    try:
        yield 1
    finally:
        events["count"] = events["count"] + 1

async def outbound(port: int, timeout: float, maximum: int) -> int:
    pending = PAYLOAD_LITERAL
    await checkpoint(0.001)
    data = await exchange(b"127.0.0.1", port, pending, maximum, timeout)
    if len(data) == 0:
        return 0
    return len(data) + data[0] + data[len(data) - 1]

@app.get("/fast")
async def fast() -> int:
    return 7

@app.get("/timer")
async def timer() -> int:
    await checkpoint(0.002)
    await sleep(0.003, 0.2)
    return 42

@app.get("/timeout")
async def timer_timeout() -> int:
    await sleep(1, 0.01)
    return 42

@app.get("/tcp")
async def tcp(port: int, timeout: float = 2.0, maximum: int = 8,
              token: int = Depends(lease, scope="request")) -> int:
    return await outbound(port, timeout, maximum)

@app.get("/released")
async def released() -> int:
    return events["count"]

""".replace("PAYLOAD_LITERAL", repr(PAYLOAD))

LIFESPAN = """\
from contextlib import asynccontextmanager
from os import environ
from typing import AsyncIterator
from fastapi import FastAPI
from pyrustc_io import tcp_exchange

PORT = int(environ["P140_LIFESPAN_PEER"])

@asynccontextmanager
async def lifespan(app: FastAPI) -> AsyncIterator[None]:
    token = await tcp_exchange(b"127.0.0.1", PORT, b"acquire", 8, 2.0)
    await tcp_exchange(b"127.0.0.1", PORT, token, 0, 10.0)
    try:
        yield
    finally:
        await tcp_exchange(b"127.0.0.1", PORT, b"shutdown", 0, 2.0)

app = FastAPI(openapi_url=None, lifespan=lifespan)

@app.get("/")
async def ready() -> int:
    return 1
"""


@contextmanager
def peer(handle, *, connections=1, exact=False):
    with socket.socket() as listening, ThreadPoolExecutor(max_workers=1) as worker:
        listening.bind(("127.0.0.1", 0))
        listening.listen()
        listening.settimeout(8)

        def serve_peer():
            for _ in range(connections):
                connection, _ = listening.accept()
                with connection:
                    connection.settimeout(6)
                    handle(connection)

        future = worker.submit(serve_peer)
        yield listening.getsockname()[1]
        future.result(timeout=8)
        if exact:
            listening.setblocking(False)
            try:
                extra, _ = listening.accept()
            except BlockingIOError:
                return
            with extra:
                raise AssertionError("unexpected extra connection to the lifespan peer")


def read_peer(connection):
    received = bytearray()
    while chunk := connection.recv(1013):
        received.extend(chunk)
    return bytes(received)


def scripted_peer(mode, events):
    def handle(connection):
        assert read_peer(connection) == PAYLOAD
        if mode == "reset":
            connection.sendall(b"partial")
            events.wait(0.02)
            connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        elif mode == "timeout":
            events.wait(0.18)
        elif mode == "limit":
            connection.sendall(b"too large for fixture")
        elif mode == "split":
            connection.sendall(b"ab")
            events.wait(0.02)
            connection.sendall(b"cd")
    return handle


def response(port, path):
    status, headers, raw = tcp_request(port, "GET", path, b"")
    return status, headers.get("content-type"), raw


def responses(server):
    with server as port, socket.socket() as unavailable:
        unavailable.bind(("127.0.0.1", 0))
        refused = unavailable.getsockname()[1]
        result = [response(port, "/timer"), response(port, "/timeout"), response(port, f"/tcp?port={refused}")]
        for mode in ("split", "eof", "reset", "timeout", "limit"):
            with peer(scripted_peer(mode, Event())) as external:
                budget = "&timeout=0.03" if mode == "timeout" else ""
                result.append(response(port, f"/tcp?port={external}{budget}"))
        return result


def hold_peer(started, release):
    def handle(connection):
        assert read_peer(connection) == PAYLOAD
        connection.sendall(b"a")
        started.set()
        if release.wait(6):
            try:
                connection.sendall(b"b")
            except OSError:
                pass
    return handle


def wait_released(port, count):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if request(port, "GET", "/released", 200) == count:
            return
        time.sleep(0.01)
    raise AssertionError(f"request resources did not reach cleanup count {count}")


def cancel_and_progress(executable):
    started, release = Event(), Event()
    with serve(executable, forbidden_diagnostic="Sanitizer") as port:
        with peer(hold_peer(started, release)) as external:
            try:
                client = socket.create_connection(("127.0.0.1", port), timeout=3)
                with client:
                    client.sendall(f"GET /tcp?port={external}&timeout=30 HTTP/1.1\r\n"
                                   "Host: localhost\r\nConnection: close\r\n\r\n".encode())
                    assert started.wait(5), "outbound reply did not start"
                    assert request(port, "GET", "/fast", 200) == 7
                    assert request(port, "GET", "/released", 200) == 0
                    client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                wait_released(port, 1)
            finally:
                release.set()
        assert request(port, "GET", "/timer", 200) == 42
        assert request(port, "GET", "/released", 200) == 1


def stop_active(executable):
    started, release = Event(), Event()
    with peer(hold_peer(started, release)) as external, socket.socket() as client:
        try:
            with serve(executable, forbidden_diagnostic="Sanitizer") as port:
                client.settimeout(5)
                client.connect(("127.0.0.1", port))
                client.sendall(f"GET /tcp?port={external}&timeout=30 HTTP/1.1\r\n"
                               "Host: localhost\r\nConnection: close\r\n\r\n".encode())
                assert started.wait(5), "outbound request did not suspend"
                # Keep the HTTP client and outbound peer open during SIGTERM.
                start = time.monotonic()
            assert time.monotonic() - start < 4.5, "server waited for graceful shutdown timeout"
        finally:
            release.set()


@contextmanager
def lifespan_process(binary, port, external):
    with subprocess.Popen(
        [binary, "--listen", f"127.0.0.1:{port}"], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        env={**os.environ, "P140_LIFESPAN_PEER": str(external)},
    ) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.kill()


def assert_connection_refused(port):
    with socket.socket() as probe:
        probe.settimeout(1)
        assert probe.connect_ex(("127.0.0.1", port)) == errno.ECONNREFUSED, port


def wait_for_lifespan_http(process, port):
    deadline = time.monotonic() + 5
    while process.poll() is None and time.monotonic() < deadline:
        try:
            assert request(port, "GET", "/", 200) == 1
            return
        except ConnectionRefusedError:
            time.sleep(0.01)
    raise AssertionError(f"service did not accept HTTP after startup on port {port}")


def lifecycle_case(binary, outcome, status, expected_diagnostic):
    started, release = Event(), Event()
    messages = []

    def handle(connection):
        message = read_peer(connection)
        messages.append(message)
        if message == b"acquire":
            connection.sendall(b"startup")
        elif message == b"startup":
            started.set()
            assert release.wait(5), "startup peer did not resume"
            if outcome == "failure":
                connection.sendall(b"invalid reply")

    shutdown_expected = outcome in {"success", "bind failure"}
    with socket.socket() as reserved:
        reserved.bind(("127.0.0.1", 0))
        port = reserved.getsockname()[1]
        if outcome != "bind failure":
            reserved.close()
        with peer(handle, connections=3 if shutdown_expected else 2, exact=True) as external:
            try:
                with lifespan_process(binary, port, external) as process:
                    assert started.wait(5), "startup did not reach outbound I/O"
                    assert process.poll() is None, "service exited while startup was suspended"
                    assert_connection_refused(port)
                    if outcome == "cancel":
                        process.terminate()
                    else:
                        release.set()
                    if outcome == "success":
                        wait_for_lifespan_http(process, port)
                        process.terminate()
                    _, diagnostic = process.communicate(timeout=5)
                    assert process.returncode == status, diagnostic
                    assert expected_diagnostic in diagnostic and b"Sanitizer" not in diagnostic, diagnostic
                    assert (b"listening" in diagnostic) == (outcome == "success"), diagnostic
                    assert_connection_refused(port)
            finally:
                release.set()
    expected = [b"acquire", b"startup"]
    if shutdown_expected:
        expected.append(b"shutdown")
    assert messages == expected, (outcome, messages)


def lifecycle(binary):
    lifecycle_case(binary, "success", 0, b"service listening")
    lifecycle_case(binary, "failure", 3, b"Native lifespan failed")
    lifecycle_case(binary, "cancel", 3, b"startup cancelled")
    lifecycle_case(binary, "bind failure", 1, b"cannot bind IPv4")
    print("v1.4 async I/O lifespan: TCP closed while startup is pending, ready after success, cleanup on bind failure")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--host", type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="v140-service-io-") as temp:
        root = Path(temp)
        source, project = service_fixture(root / "external-io", APP)
        native = root / "external-io.elf"
        lifecycle_source, lifecycle_project = service_fixture(root / "lifecycle", LIFESPAN)
        lifecycle_elf = root / "lifecycle.elf"
        if options.cli:
            build(options.cli, project, native, host="generalized-io.a")
            with patch.dict(os.environ, {"PYTHONPATH": str(SDK)}):
                reference = responses(cpython_server(source.parent, "main:app"))
            actual = responses(serve(native))
            assert actual == reference, (actual, reference)
            assert [result[0] for result in actual] == [200, 500, 500, 200, 200, 500, 500, 500]
            assert actual[0][2] == b"42" and actual[3][2] == b"201" and actual[4][2] == b"0"
            preserved = digest(native)
            source.write_text(APP.replace("await checkpoint(0.002)", "checkpoint(0.002)"), encoding="utf-8")
            checked = invoke(options.cli, "check", "--project", project, expected=1)
            built = invoke(options.cli, "build", "--project", project, "-o", native, expected=1)
            assert checked.stderr == built.stderr and "unresolved service effect" in checked.stderr
            assert digest(native) == preserved
            build(options.cli, lifecycle_project, lifecycle_elf)
        else:
            assert options.compiler and options.host
            failed = root / "fault.elf"
            build_sanitized(options.compiler, options.host, source.parent, "main", "app", "preserve",
                            native, fault_output=failed, fault_route=1, fault_after=1)
            with serve(failed, forbidden_diagnostic="Sanitizer") as port:
                assert response(port, "/timer") == (500, "text/plain; charset=utf-8", b"Internal Server Error")
                assert request(port, "GET", "/timer", 200) == 42
            build_sanitized(options.compiler, options.host, lifecycle_source.parent, "main", "app", "preserve",
                            lifecycle_elf)
        lifecycle(lifecycle_elf)
        cancel_and_progress(native)
        stop_active(native)
    detail = "8 TCP matches, async lifespan and preserved ELF" if options.cli else "sanitizer and allocation failure recovery"
    print(f"v1.4 async I/O: {detail}, parallel request, disconnect cleanup and shutdown with pending I/O")


if __name__ == "__main__":
    main()
