"""Check A7-A dependency lifetime responses and per-request cleanup over TCP."""

import argparse
from hashlib import file_digest
import json
import os
from pathlib import Path
import runpy
import socket
import struct
import sys


ROOT = Path(__file__).resolve().parent
A1 = runpy.run_path(str(ROOT / "verify-v178-http-a1.py"))
CONTEXT = runpy.run_path(str(ROOT / "verify-v178-http-a3-context.py"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    oracle = args.out / "oracle.json"
    paths = ["/lifetime", "/lifetime-error"]
    command = [sys.executable, str(ROOT / "verify-v178-dependency-oracle.py"), "--serve", str(oracle)]
    with A1["server"](command, args.out / "cpython.log") as port:
        reference = [A1["request"](port, "GET", path) for path in paths]
    os.environ["PYR_HTTP_A4_TRACE"] = "1"
    native_log = args.out / "native.log"
    with A1["server"]([str(args.native.resolve())], native_log) as port:
        native = [A1["request"](port, "GET", path) for path in paths]
    assert native == reference, (reference, native)
    common_events = ["resource:startup", "app:startup", "request:enter", "function:enter",
                     "handler", "function:exit", "request:exit", "app:shutdown", "resource:shutdown"]
    event_types = [*common_events, "lifetime:head:200", "lifetime:head:409", "wire:final-accepted:1"]
    native_events = [line for line in native_log.read_text().splitlines() if line in event_types]
    reference_events = json.loads(oracle.read_text())["state"]["events"]
    assert [line for line in reference_events if line in common_events] == [
        line for line in native_events if line in common_events
    ], (reference_events, native_events)
    assert native_events == [
        "resource:startup", "app:startup", "request:enter", "function:enter", "handler", "function:exit",
        "lifetime:head:200", "wire:final-accepted:1", "request:exit", "request:enter", "request:exit",
        "lifetime:head:409", "app:shutdown", "resource:shutdown",
    ], native_events

    cancel_log = args.out / "disconnect.log"
    os.environ["PYR_HTTP_A4_HOLD_MS"] = "500"
    with A1["server"]([str(args.native.resolve())], cancel_log) as port:
        with socket.create_connection(("127.0.0.1", port), timeout=3) as handle:
            handle.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            handle.sendall(b"GET /lifetime HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            CONTEXT["wait_for"](cancel_log, "lifetime:head:200", 1)
        CONTEXT["wait_for"](cancel_log, "request:exit", 1)
        assert CONTEXT["count"](cancel_log, "wire:final-accepted:1") == 0
        assert A1["request"](port, "GET", "/health")[0] == 200
    assert CONTEXT["count"](cancel_log, "request:exit") == 1
    for log in (native_log, cancel_log):
        assert not any(text in log.read_text() for text in
                       ("AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:"))
    with args.native.open("rb") as binary:
        identity = file_digest(binary, "sha256").hexdigest()
    (args.out / "tcp.json").write_text(json.dumps({
        "cpython": reference, "native": native, "native_events": native_events,
        "disconnect_request_cleanup": 1, "elf": identity,
    }, indent=2) + "\n")
    print("2/2 lifetime TCP replies, startup/shutdown order and single disconnect cleanup passed")


if __name__ == "__main__":
    main()
