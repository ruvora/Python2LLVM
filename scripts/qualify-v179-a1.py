"""Qualify V179 workload inputs on original Python, S09 Native, and practical Rust."""

from argparse import ArgumentParser
import asyncio
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from hashlib import file_digest
from importlib.metadata import version
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from threading import Barrier
from unittest.mock import patch
import json
import os
import platform
import runpy
import socket
import struct
import sys


SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
ORDER = runpy.run_path(str(SCRIPTS / "verify-v178-http-a3-order.py"))
AUTH = runpy.run_path(str(SCRIPTS / "verify-v178-http-a5-protected.py"))
STREAM = runpy.run_path(str(SCRIPTS / "verify-v178-http-a4-stream.py"))
CONTROL = runpy.run_path(str(SCRIPTS / "verify-v178-r1-controls.py"))
SERVER = CONTROL["SERVER"]
REQUEST = CONTROL["request"]
STOCK = ORDER["STOCK"]
BASELINE = ROOT / "dist/pyrustc-native-baseline.json"
SOURCE = {
    "a7a": ROOT / "compat/web/apps/fastapi_reference/app.py",
    "a7b": ROOT / "compat/web/apps/stock_reservation",
}
PRESSURE = ROOT / "target/native-v178/a4-close/pressure"
PRESSURE_SOURCE = ROOT / "target/native-v178/a4/stream-pressure.py"
HEALTH = ("GET", "/health", None, {})
READ = ("GET", "/stock/notebook", None, {})
STREAM_GET = ("GET", "/stream", None, {})
JSON_HEADERS = {"Content-Type": "application/json"}


def sha(path):
    with Path(path).open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def reserve(payload):
    return ("POST", "/reservations", payload, JSON_HEADERS)


def order_cases(name):
    return {key: ("POST", "/v1/items" + suffix, body.encode(), JSON_HEADERS)
            for key, suffix, body in ORDER[name]}


def authorize(token):
    return ("GET", "/protected", None, {} if token is None else {"Authorization": token})


def contract(response):
    # Compare JSON structure with ordered arrays and preserve exact bytes for
    # successful public-model output. Header order outside repeated fields is immaterial.
    result = dict(response)
    if response["status"] == 422:
        result.pop("body_hex")
        result["error_detail"] = json.loads(bytes.fromhex(response["body_hex"]))
    return result


def cases(port, requests, expected):
    responses = {name: REQUEST(port, request) for name, request in requests.items()}
    assert [reply["status"] for reply in responses.values()] == expected, responses
    return {name: contract(reply) for name, reply in responses.items()}


def auth_cases(port):
    observed = {}
    for name, token in AUTH["CASES"]:
        observed[name] = AUTH["request"](port, "/protected", token)
    assert [row["status"] for row in observed.values()] == [401, 401, 401, 401, 403, 200, 200]
    assert [row["challenge"] for row in observed.values()] == ["Bearer"] * 4 + [None] * 3
    return observed


APP02 = order_cases("MODEL_ERRORS") | {
    f"syntax_{name}": ("POST", "/v1/items/bad", payload, JSON_HEADERS)
    for name, payload in ORDER["SYNTAX"]
}
NORMAL = order_cases("GOOD")
RESERVE_TWO = reserve(b'{"sku":"notebook","units":2}')
MIX_B = {
    "read": READ, "reserve": RESERVE_TWO, "reserve_again": RESERVE_TWO,
    "conflict": RESERVE_TWO,
    "validation": reserve(b'{"sku":"","units":0,"z_extra":1,"a_extra":2}'),
    "final": READ,
}
MIX_A = [
    NORMAL["alias_decimal"], APP02["nested_multiple"], NORMAL["nested_label"], STREAM_GET,
    authorize("Bearer reader-token"), authorize("Bearer guest-token"), NORMAL["decimal_number"], STREAM_GET,
]
EXPECTED_MIX_A = [200, 422, 200, 200, 200, 403, 200, 200]


def stock_state(port, quantity):
    response = REQUEST(port, READ)
    assert response["status"] == 200
    assert json.loads(bytes.fromhex(response["body_hex"])) == {"sku": "notebook", "available": quantity}
    return response


def reservation_race(port):
    initial = stock_state(port, 5)
    start = Barrier(3, timeout=5)

    def reserve_together(_):
        start.wait()
        return REQUEST(port, RESERVE_TWO)

    with ThreadPoolExecutor(max_workers=3) as pool:
        responses = list(pool.map(reserve_together, range(3)))
    assert Counter(reply["status"] for reply in responses) == {201: 2, 409: 1}
    success = sorted(json.loads(bytes.fromhex(reply["body_hex"]))["remaining"]
                     for reply in responses if reply["status"] == 201)
    assert success == [1, 3]
    return {"initial": initial, "replies": sorted(responses, key=lambda reply: reply["body_hex"]),
            "final": stock_state(port, 1)}


def mixed_a7a(port):
    def execute(index):
        request = MIX_A[index]
        if request == STREAM_GET:
            return STREAM["get_stream"](port)
        result = REQUEST(port, request)
        assert result["status"] == EXPECTED_MIX_A[index], result
        return contract(result)

    with ThreadPoolExecutor(max_workers=4) as pool:
        return list(pool.map(execute, range(len(MIX_A))))


def partial_ingress(port):
    initial = stock_state(port, 5)
    with socket.create_connection(("127.0.0.1", port), timeout=4) as client:
        client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        body = b'{"sku":"notebook","units":2}'
        client.sendall(f"POST /reservations HTTP/1.1\r\nHost: localhost\r\n"
                       f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n".encode()
                       + body[:1])
        independent = stock_state(port, 5)
    return {"initial": initial, "independent": independent, "after_cancel": stock_state(port, 5)}


def slow_stream(port, log, arm):
    with socket.create_connection(("127.0.0.1", port), timeout=5) as client:
        client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        client.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        with client.makefile("rb") as reader:
            status, headers = STREAM["read_head"](reader)
            assert status == 200 and headers["transfer-encoding"] == ["chunked"]
            length = int(reader.readline().strip(), 16)
            first = reader.read(length)
            assert first == b"first\n" and reader.read(2) == b"\r\n"
            reply = REQUEST(port, HEALTH)
            assert reply["status"] == 200
            assert "stream:closed" not in log.read_text().splitlines(), (arm, log.read_text())
    if arm != "cpython":
        STREAM["wait"](log, "stream:closed")
    if arm == "native":
        STREAM["wait"](log, "app:drop:stream")
        assert log.read_text().splitlines().count("app:drop:stream") == 1
    return {"published_status": status, "first_body_hex": first.hex(), "concurrent_health": reply}


def qualify_pressure(rust, out):
    manifest = json.loads((PRESSURE / "build.json").read_bytes())
    assert sha(PRESSURE_SOURCE) == manifest["source"]
    assert sha(PRESSURE / "app") == manifest["elf"]
    reference = [sys.executable, "-u", str(SCRIPTS / "verify-v178-http-a4-stream.py"),
                 "--serve", str(PRESSURE_SOURCE)]
    with SERVER(reference, out / "cpython-APP04-pressure.log") as port:
        expected = STREAM["get_stream"](port)
    assert [size for size, _ in expected[3]] == [262144, 262144, 32768]
    with patch.dict(os.environ, PYR_V179_STREAM_PRESSURE="1"):
        with SERVER([str(rust.resolve())], out / "rust-APP04-pressure.log") as port:
            observed = STREAM["get_stream"](port)
    assert observed == expected
    with patch.dict(os.environ, PYR_HTTP_A4_TRACE="1"):
        delivered = STREAM["backpressure"]([str((PRESSURE / "app").resolve())], out, expected[3])
    assert delivered == 557056
    return {"bytes": delivered, "cpython_and_rust": observed, "native_fixture": manifest["elf"],
            "python_fixture": manifest["source"], "native_preserved_contract": sha(PRESSURE / "build.json")}


def command(arm, app, binary, stream_witness=False):
    if arm != "cpython":
        return [str(binary.resolve())]
    if stream_witness:
        return [sys.executable, "-u", str(SCRIPTS / "verify-v178-http-a4-stream.py"), "--serve", str(SOURCE[app])]
    return [sys.executable, "-u", str(SCRIPTS / "verify-v178-r1-controls.py"), "--serve", app]


def probe(arm, binaries, out):
    work = {
        "APP01": ("a7a", lambda port: cases(port, NORMAL, [200] * len(NORMAL))),
        "APP02": ("a7a", lambda port: cases(port, APP02, [422] * len(APP02))),
        "APP03": ("a7a", auth_cases),
        "APP04": ("a7a", STREAM["get_stream"]),
        "APP05": ("a7b", lambda port: cases(port, {"initial": READ, "reserve": RESERVE_TWO, "final": READ},
                                            [200, 201, 200])),
        "APP06": ("a7b", reservation_race),
        "APP07": ("a7b", lambda port: cases(port, MIX_B, [200, 201, 201, 409, 422, 200])),
        "APP09": ("a7a", mixed_a7a),
    }
    result = {}
    for gate, (app, check) in work.items():
        with SERVER(command(arm, app, binaries.get(app)), out / f"{arm}-{gate}.log") as port:
            result[gate] = check(port)
    with SERVER(command(arm, "a7b", binaries.get("a7b")), out / f"{arm}-APP08-ingress.log") as port:
        ingress = partial_ingress(port)
    trace = {"PYR_HTTP_A4_TRACE": "1", "PYR_A4_REFERENCE_HOLD_MS": "300",
             "PYR_HTTP_A4_HOLD_MS": "300", "PYR_V179_STREAM_HOLD_MS": "300"}
    log = out / f"{arm}-APP08-stream.log"
    with patch.dict(os.environ, trace), SERVER(command(arm, "a7a", binaries.get("a7a"), True), log) as port:
        output = slow_stream(port, log, arm)
    lines = log.read_text().splitlines()
    assert lines.count("stream:closed") == 1
    assert [line for line in lines if line in ("app:shutdown", "resource:shutdown")] == [
        "app:shutdown", "resource:shutdown",
    ]
    result["APP08"] = {"ingress": ingress, "output": output}
    return result


def encode(request):
    method, path, body, headers = request
    return {"method": method, "path": path, "body_hex": body.hex() if body is not None else None, "headers": headers}


def corpus():
    return {
        "APP01": {"requests": {key: encode(value) for key, value in NORMAL.items()}},
        "APP02": {"requests": {key: encode(value) for key, value in APP02.items()}},
        "APP03": {"requests": {key: encode(authorize(token)) for key, token in AUTH["CASES"]}},
        "APP04": {"request": encode(STREAM_GET)},
        "APP05": {"sequence": [encode(READ), encode(RESERVE_TWO), encode(READ)], "initial_stock": 5},
        "APP06": {"request": encode(RESERVE_TWO), "simultaneous": 3, "initial_stock": 5, "final_stock": 1},
        "APP07": {"sequence": [encode(request) for request in MIX_B.values()], "initial_stock": 5},
        "APP08": {"stream": encode(STREAM_GET), "independent": encode(HEALTH), "ingress": encode(RESERVE_TWO),
                  "initial_stock": 5, "pause_ms": 300},
        "APP09": {"cycle": [encode(item) for item in MIX_A], "concurrency": 4, "soak_seconds": 1800},
    }


def dump(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def serve_delayed(port):
    import uvicorn

    spec = spec_from_file_location("v179_slow_reference", SOURCE["a7a"])
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    app = module.create_app()

    async def wrapper(scope, receive, send):
        async def controlled_send(event):
            if scope.get("path") == "/stream" and event["type"] == "http.response.body":
                await asyncio.sleep(.3)
            await send(event)

        await app(scope, receive, controlled_send)

    uvicorn.run(wrapper, host="127.0.0.1", port=port, http="h11", ws="none",
                access_log=False, log_level="error")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path, help="S09 candidate directory")
    parser.add_argument("rust", type=Path, help="practical Rust controls")
    parser.add_argument("out", type=Path)
    parser.add_argument("--a3-candidate-receipt", type=Path)
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    baseline = json.loads(BASELINE.read_bytes())
    assert (baseline["release"], baseline["candidate"], baseline["status"]) == ("V178", "S09", "official")
    release = json.loads((ROOT / "dist/pyrustc-v178-linux-x86_64.manifest.json").read_bytes())
    binaries = {"cpython": {}, "native": {app: args.native / app / "app" for app in SOURCE},
                "rust": {app: args.rust / app for app in SOURCE}}
    expected_native = {app: release["profiles"][f"native-{app}"] for app in SOURCE}
    if args.a3_candidate_receipt:
        candidate = json.loads(args.a3_candidate_receipt.read_bytes())
        assert candidate["frozen_elf"] == expected_native["a7a"]
        expected_native["a7a"] = candidate["elf"]
    assert {app: sha(path) for app, path in binaries["native"].items()} == expected_native
    args.out.mkdir()
    dump(args.out / "corpus.json", corpus())
    results = {}
    for arm, paths in binaries.items():
        results[arm] = probe(arm, paths, args.out)
        dump(args.out / f"{arm}-wire.json", results[arm])
        print(f"{arm} APP01–APP09 TCP probes completed", flush=True)
    pressure = qualify_pressure(binaries["rust"]["a7a"], args.out)
    dump(args.out / "stream-pressure.json", pressure)
    verdicts = {gate: {arm: "MATCH" if results[arm][gate] == expected else "MISMATCH"
                      for arm in ("native", "rust")} for gate, expected in results["cpython"].items()}
    sources = [SOURCE["a7a"], *sorted(SOURCE["a7b"].glob("*.py"))]
    receipt = {
        "scope": "TCP and observable effects preflight, no service performance verdict",
        "baseline": sha(BASELINE), "corpus": sha(args.out / "corpus.json"),
        "oracle": {"python": platform.python_version(), "fastapi": version("fastapi"), "uvicorn": version("uvicorn")},
        "sources": {str(path.relative_to(ROOT)): sha(path) for path in sources},
        "tool": sha(__file__), "elf": {arm: {app: sha(path) for app, path in paths.items()}
                                      for arm, paths in binaries.items() if paths},
        "wire": {arm: sha(args.out / f"{arm}-wire.json") for arm in binaries},
        "stream_pressure": sha(args.out / "stream-pressure.json"),
        "verdicts": verdicts,
    }
    if args.a3_candidate_receipt:
        receipt["a3_candidate"] = sha(args.a3_candidate_receipt)
    dump(args.out / "qualification.json", receipt)
    print(json.dumps(verdicts, ensure_ascii=False), flush=True)
    if not all(verdict == "MATCH" for row in verdicts.values() for verdict in row.values()):
        raise SystemExit(1)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--serve-delayed"]:
        serve_delayed(int(sys.argv[2]))
    else:
        main()
