"""Check A7-A request context through a real timer, overlap, and disconnect."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from hashlib import file_digest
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
import sys
from threading import Event
import time


SERVER = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a1.py")))["server"]


def serve(source, port):
    import uvicorn

    spec = spec_from_file_location("v178_context_source", source)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    uvicorn.run(module.create_app(), host="127.0.0.1", port=port, http="h11", ws="none",
                access_log=False, log_level="error")


def request(port, path, token=None, sent=None):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        headers = {"Connection": "close"}
        if token is not None:
            headers["x-request-id"] = token
        client.request("GET", path, headers=headers)
        if sent is not None:
            sent.set()
        reply = client.getresponse()
        return [reply.status, reply.getheader("x-reference-framework"), json.loads(reply.read())]


def count(log, event):
    return log.read_text().splitlines().count(event)


def wait_for(log, event, amount):
    deadline = time.monotonic() + 5
    while count(log, event) < amount:
        assert time.monotonic() < deadline, log.read_text()
        time.sleep(0.005)


def overlap(port, path, native, log):
    sent = Event()
    waited = count(log, "a3-timer:wait")
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(request, port, path, "slow", sent)
        assert sent.wait(2)
        if native:
            wait_for(log, "a3-timer:wait", waited + 1)
        assert request(port, "/health") == [200, "fastapi", {"ok": True, "framework": "fastapi"}]
        assert not pending.done(), "health waited for the independent timer"
        return pending.result()


def disconnect(port, path, log):
    waited = count(log, "a3-timer:wait")
    resumed = count(log, "a3-timer:resume")
    with socket.create_connection(("127.0.0.1", port), timeout=2) as handle:
        handle.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        handle.sendall(f"GET {path} HTTP/1.1\r\nHost: localhost\r\nx-request-id: cancelled\r\n\r\n".encode())
        wait_for(log, "a3-timer:wait", waited + 1)
    wait_for(log, "a3-timer:cancel", 1)
    assert count(log, "a3-timer:cancel") == 1 and count(log, "a3-timer:resume") == resumed
    assert request(port, "/health")[0] == 200


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve(Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--context", default="/context")
    parser.add_argument("--label", default="")
    parser.add_argument("--slow", action="store_true")
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True)
    reference = [sys.executable, "-u", __file__, "--serve", str(args.source)]
    tokens = [None, "", "café"] + [f"request-{index}" for index in range(13)]
    os.environ["PYR_HTTP_A3_TRACE"] = "1"
    checks = []
    for profile, command in (("cpython", reference), ("native", [str(args.native.resolve())])):
        log = args.out / f"{profile}.log"
        with SERVER(command, log) as port:
            with ThreadPoolExecutor(max_workers=8) as pool:
                responses = list(pool.map(lambda token: request(port, args.context, token), tokens))
            for token, response in zip(tokens, responses):
                expected = {"before": token or "", "after": token or ""}
                if args.label:
                    expected["label"] = args.label
                assert response == [200, "fastapi", expected], response
            if args.slow:
                responses.append(overlap(port, args.context, profile == "native", log))
                if profile == "native":
                    disconnect(port, args.context, log)
        assert not any(text in log.read_text() for text in (
            "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
        )), log.read_text()
        checks.append(responses)
    assert checks[0] == checks[1], checks
    with args.native.open("rb") as binary:
        identity = file_digest(binary, "sha256").hexdigest()
    (args.out / "tcp.json").write_text(json.dumps({"responses": checks[1], "overlap": args.slow,
                                                   "cancel": args.slow, "elf": identity}, indent=2) + "\n")
    print(f"{len(checks[1])} TCP context comparisons passed")


if __name__ == "__main__":
    main()
