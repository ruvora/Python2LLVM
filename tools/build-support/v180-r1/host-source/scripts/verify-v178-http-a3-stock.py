"""Compare original A7-B calls and their generated ELF on independent TCP servers."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
from importlib import import_module
from importlib.metadata import version
import json
from pathlib import Path
import platform
import runpy
import socket
import struct
import sys
from threading import Barrier
from types import ModuleType


ROOT = Path(__file__).resolve().parents[1]
SERVER = runpy.run_path(str(ROOT / "scripts/verify-v178-http-a1.py"))["server"]


def serve(source, port):
    import uvicorn

    package = ModuleType("v178_stock_source")
    package.__path__ = [str(source)]
    sys.modules[package.__name__] = package
    factory = import_module(f"{package.__name__}.app").create_app
    uvicorn.run(factory(), host="127.0.0.1", port=port, http="h11", ws="none",
                access_log=False, log_level="error")


def request(port, path, payload=None, method=None):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        headers = {"Connection": "close"}
        body = None
        if payload is not None:
            body = json.dumps(payload).encode()
            headers["Content-Type"] = "application/json"
        client.request(method or ("GET" if body is None else "POST"), path, body, headers)
        reply = client.getresponse()
        return [reply.status, reply.getheader("Content-Type"), reply.getheader("Allow"), json.loads(reply.read())]


def abort_before_body(port, path):
    with socket.create_connection(("127.0.0.1", port), timeout=3) as connection:
        connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        connection.sendall(f"POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 32\r\n"
                           "Content-Type: application/json\r\n\r\n{".encode())


def check(port, stock, reservations, penalty, bump, visits):
    lookup = f"{stock}/notebook"
    ordered = [
        request(port, lookup), request(port, f"{stock}/%6eotebook"),
        request(port, f"{stock}/%256eotebook"), request(port, f"{stock}/unknown"),
        request(port, reservations, {"sku": "", "units": 0, "z_extra": 1, "a_extra": 2}),
        request(port, reservations, {"sku": 1, "units": "bad"}),
        request(port, reservations, {"sku": "notebook"}),
        request(port, reservations, method="GET"),
    ]
    assert [result[0] for result in ordered] == [200, 200, 404, 404, 422, 422, 422, 405], ordered
    assert ordered[0] == ordered[1] and ordered[0][3] == {"sku": "notebook", "available": 5 + bump}
    assert [entry["loc"] for entry in ordered[4][3]["detail"]] == [
        ["body", "sku"], ["body", "units"], ["body", "z_extra"], ["body", "a_extra"],
    ]
    abort_before_body(port, reservations)
    assert request(port, lookup) == ordered[0]

    start = Barrier(3, timeout=4)

    def reserve(index):
        start.wait()
        return {"id": index, "response": request(port, reservations, {"sku": "notebook", "units": 2})}

    with ThreadPoolExecutor(max_workers=3) as pool:
        concurrent = list(pool.map(reserve, range(3)))
    passed = sorted((row["response"][3] for row in concurrent if row["response"][0] == 201),
                    key=lambda value: value["remaining"], reverse=True)
    failed = [row["response"][3] for row in concurrent if row["response"][0] == 409]
    expected_remaining = [3 - penalty, 1 - 2 * penalty]
    assert passed == [{"sku": "notebook", "reserved": 2, "remaining": remaining, "visits": visits}
                      for remaining in expected_remaining], concurrent
    assert failed == [{"detail": "insufficient stock"}], concurrent
    final = request(port, lookup)
    assert final[3] == {"sku": "notebook", "available": expected_remaining[-1] + bump}, final
    return {"sequential": ordered, "concurrent": concurrent, "final": final}


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve(Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--stock", default="/stock")
    parser.add_argument("--reservations", default="/reservations")
    parser.add_argument("--penalty", default=0, type=int)
    parser.add_argument("--bump", default=0, type=int)
    parser.add_argument("--visits", default=[1, 1, 2], nargs=3, type=int)
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True)
    results = []
    for profile, command in (("cpython", [sys.executable, "-u", __file__, "--serve", str(args.source)]),
                             ("native", [str(args.native.resolve())])):
        log = args.out / f"{profile}.log"
        with SERVER(command, log) as port:
            results.append(check(port, args.stock, args.reservations, args.penalty, args.bump, args.visits))
        assert not any(marker in log.read_text() for marker in (
            "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
        )), log.read_text()
    reference, native = results
    assert reference["sequential"] == native["sequential"] and reference["final"] == native["final"], results
    def responses(data):
        return sorted(json.dumps(row["response"], sort_keys=True) for row in data["concurrent"])

    assert responses(reference) == responses(native), results
    (args.out / "tcp.json").write_text(json.dumps({"cpython": reference, "native": native}, indent=2) + "\n")
    print("8 differential TCP requests, 3 concurrent reservations, aborted ingress, and final stock passed")


if __name__ == "__main__":
    main()
