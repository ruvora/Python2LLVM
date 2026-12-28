"""Verify generated FastAPI resource scopes over real loopback TCP."""

import argparse
from contextlib import closing
from http.client import HTTPConnection
from importlib.metadata import version
from importlib.util import module_from_spec, spec_from_file_location
import json
import os
from pathlib import Path
import platform
import runpy
import socket
import struct
import subprocess
import sys
import time
from unittest.mock import patch


A1 = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a1.py")))
ROOT = Path(__file__).resolve().parents[1]


def serve(source, mode, port):
    import uvicorn

    sys.path.insert(0, str(ROOT))
    spec = spec_from_file_location("compat.web.apps.a2_scoped_reference", source)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    app = module.create_app(mode)

    async def observed(scope, receive, send):
        async def observe_send(message):
            await send(message)
            if message["type"] == "http.response.start":
                print(f"response:publish:{message['status']}", flush=True)
            elif message["type"] == "http.response.body" and not message.get("more_body", False):
                print("response:body-accepted", flush=True)

        await app(scope, receive, observe_send)

    uvicorn.run(observed, host="127.0.0.1", port=port, http="h11", ws="none", lifespan="on",
                loop="asyncio", access_log=False, log_level="error")


def request(port, mode):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as connection:
        connection.request("GET", "/scoped", headers={"Connection": "close", "x-a2-mode": str(mode)})
        response = connection.getresponse()
        return [response.status, response.headers.get("content-type"), response.read().decode()]


def events(text):
    return [line for line in text.splitlines() if line.startswith(
        ("app:", "outer:", "inner:", "request:", "function:", "endpoint", "response:", "transport:"))]


def check_sanitizer(text):
    assert not any(marker in text for marker in (
        "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:")), text


def wait_for_event(log, event):
    deadline = time.monotonic() + 4
    while event not in events(log.read_text()):
        assert time.monotonic() < deadline, log.read_text()
        time.sleep(0.01)


def compare(command, log, replacement, is_reference):
    with A1["server"](command, log) as port:
        results = []
        for status, mode in ((200, 0), (503, 2), (409, 1), (replacement, 3)):
            response = request(port, mode)
            assert response[0] == status, response
            if mode == 0:
                wait_for_event(log, "request:release")
            results.append(response)
    log_text = log.read_text()
    check_sanitizer(log_text)
    sequence = events(log_text)
    expected = ["outer:acquire", "inner:acquire", "app:start",
                "request:acquire", "function:acquire", "endpoint", "function:release",
                "response:publish:200", "response:body-accepted", "request:release",
                "request:acquire", "function:acquire-failed", "request:release", "response:publish:503",
                "request:acquire", "function:acquire", "endpoint", "function:release", "request:release",
                "response:publish:409", "request:acquire", "function:acquire", "endpoint",
                "function:release", "request:release", f"response:publish:{replacement}",
                "app:shutdown", "inner:release", "outer:release"]
    if is_reference:
        for status in (503, 409, replacement):
            expected.insert(expected.index(f"response:publish:{status}") + 1, "response:body-accepted")
    assert sequence == expected, sequence
    return {"tcp": results, "events": sequence}


def check_start_failure(command, path, mode, is_reference):
    result = subprocess.run([*command, str(mode), "0"], capture_output=True, text=True, timeout=10,
                            preexec_fn=A1["set_stack"])
    log = result.stdout + result.stderr
    path.write_text(log)
    check_sanitizer(log)
    assert result.returncode == (3 if is_reference else 1) and "listening" not in log, log
    expected = (["outer:acquire", "inner:acquire", "app:startup-failed", "inner:release", "outer:release"]
                if mode == 6 else ["outer:acquire", "inner:acquire-failed", "outer:release"])
    assert events(log) == expected, log
    return {"mode": mode, "exit": result.returncode, "events": expected}


def check_disconnect(native, log):
    with patch.dict(os.environ, PYR_HTTP_A2_HOLD_BODY_MS="1500"):
        with A1["server"]([str(native)], log) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=3) as connection:
                connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                connection.sendall(b"GET /scoped HTTP/1.1\r\nHost: localhost\r\nx-a2-mode: 4\r\n\r\n")
                received = bytearray()
                while b"\r\n\r\n" not in received:
                    chunk = connection.recv(4096)
                    assert chunk, received
                    received.extend(chunk)
                head, pending = received.split(b"\r\n\r\n", 1)
                assert head.startswith(b"HTTP/1.1 200 ") and not pending, received
            wait_for_event(log, "transport:cancelled")
            wait_for_event(log, "request:release")
    log_text = log.read_text()
    check_sanitizer(log_text)
    expected = ["outer:acquire", "inner:acquire", "app:start", "request:acquire", "function:acquire",
                "endpoint", "function:release", "response:publish:200", "transport:cancelled", "request:release",
                "app:shutdown", "inner:release", "outer:release"]
    assert events(log_text) == expected, log_text
    return expected


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve(Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--replacement-status", type=int, default=418)
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True, exist_ok=False)
    reference = [sys.executable, "-u", __file__, "--serve", str(args.source)]
    native = [str(args.native)]
    spec, result = (compare([*cmd, "0"], args.out / f"{label}.log", args.replacement_status, is_reference)
                    for cmd, label, is_reference in ((reference, "cpython", True), (native, "native", False)))
    assert result["tcp"] == spec["tcp"], (result, spec)
    startups = {label: [check_start_failure(cmd, args.out / f"{label}-startup-{mode}.log", mode, is_reference)
                        for mode in (6, 7)]
                for cmd, label, is_reference in ((reference, "cpython", True), (native, "native", False))}
    cancelled = check_disconnect(args.native, args.out / "native-disconnect.log")
    evidence = {"cpython": spec, "native": result, "startup": startups, "disconnect": cancelled,
                "python": platform.python_version(), "fastapi": version("fastapi"), "stack_bytes": 8 * 1024 * 1024}
    (args.out / "tcp.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print("4 TCP responses and cleanup traces, 2 startup failures, 1 disconnect, and normal shutdown passed")


if __name__ == "__main__":
    main()
