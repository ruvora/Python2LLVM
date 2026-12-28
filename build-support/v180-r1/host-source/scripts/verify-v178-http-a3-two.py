"""Verify a two-await guest and inject cancellation and timer faults at both sites."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import runpy
import socket
import struct
import sys
from unittest.mock import patch


CONTEXT = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a3-context.py")))
SERVER, wait = CONTEXT["SERVER"], CONTEXT["wait_for"]


def request(port, left, right, path="/two"):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request("GET", path, headers={"x-a3-first": left, "x-a3-second": right, "Connection": "close"})
        response = client.getresponse()
        data = response.read()
        return response.status, json.loads(data) if response.status == 200 else data.decode()


def events(log):
    text = log.read_text()
    assert not any(marker in text for marker in (
        "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
    )), text
    return [line for line in text.splitlines() if line.startswith("two:")]


def normal(commands, out):
    cases = [("first", "second"), ("", "nonempty"), ("one", ""),
             ("cafè", "dolcé"), ("same", "same"), ('"quoted"', "\\tail")]
    all_results = []
    for label, command in commands:
        log = out / f"{label}.log"
        with SERVER(command, log) as port:
            with ThreadPoolExecutor(max_workers=6) as pool:
                jobs = [pool.submit(request, port, first, second) for first, second in cases]
                if label == "native":
                    wait(log, "two:wait:2", 1)
                    assert request(port, "", "", "/health") == (200, {"ok": True})
                    assert any(not job.done() for job in jobs)
                results = [job.result() for job in jobs]
        assert results == [(200, {"first": first, "second": second}) for first, second in cases], results
        all_results.append(results)
        if label == "native":
            trace = events(log)
            expected = ["two:wait:1", "two:resume:1", "two:wait:2", "two:resume:2", "two:drop:2"]
            assert len(trace) == len(cases) * len(expected) and all(trace.count(event) == len(cases) for event in expected)
    assert all_results[0] == all_results[1]
    return all_results[1]


def terminal(command, out, stage, injected):
    log = out / f"{'failure' if injected else 'cancel'}-{stage}.log"
    expected = ["two:wait:1"]
    if stage == 2:
        expected.extend(["two:resume:1", "two:wait:2"])
    with SERVER(command, log) as port:
        if injected:
            assert request(port, "retained", "next") == (500, "Internal Server Error")
            expected.append(f"two:failure:{stage}")
        else:
            with socket.create_connection(("127.0.0.1", port), timeout=3) as client:
                client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                client.sendall(b"GET /two HTTP/1.1\r\nHost: localhost\r\nx-a3-first: retained\r\nx-a3-second: next\r\n\r\n")
                wait(log, f"two:wait:{stage}", 1)
            expected.append(f"two:cancel:{stage}")
        wait(log, f"two:drop:{stage}", 1)
        assert request(port, "", "", "/health") == (200, {"ok": True})
    expected.append(f"two:drop:{stage}")
    observed = events(log)
    assert observed == expected, observed
    return observed


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        CONTEXT["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    native = [str(args.native.resolve())]
    reference = [sys.executable, "-u", __file__, "--serve", str(args.source)]
    with patch.dict(os.environ, PYR_HTTP_A3_TRACE="1", PYR_HTTP_A3_INJECT_TIMER=""):
        checks = {"complete": normal([("cpython", reference), ("native", native)], args.out)}
        checks["cancel"] = [terminal(native, args.out, stage, False) for stage in (1, 2)]
        checks["failure"] = []
        for stage, leg in enumerate(("first", "second"), 1):
            with patch.dict(os.environ, PYR_HTTP_A3_INJECT_TIMER=leg):
                checks["failure"].append(terminal(native, args.out, stage, True))
    (args.out / "tcp.json").write_text(json.dumps(checks, indent=2) + "\n")
    print("6 concurrent TCP comparisons, health overlap, and cancellation/failure at both waits passed")


if __name__ == "__main__":
    main()
