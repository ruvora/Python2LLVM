"""Preflight real Rust controls against the original apps before timing G01–G07."""

import argparse
from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import runpy
import sys


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
A7A = ROOT / "compat/web/apps/fastapi_reference/app.py"
A7B = ROOT / "compat/web/apps/stock_reservation"
ORDER = runpy.run_path(str(HERE / "verify-v178-http-a3-order.py"))
SERVER = ORDER["CONTEXT"]["SERVER"]
HASH = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))["hash_file"]


def request(port, case):
    method, path, body, headers = case
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as connection:
        connection.request(method, path, body=body, headers={"Connection": "close", **headers})
        reply = connection.getresponse()
        return {"status": reply.status, "body_hex": reply.read().hex(),
                "headers": {key: reply.getheader(key) for key in ("Content-Type", "Allow", "x-reference-framework")}}


def stock_cases():
    post = {"Content-Type": "application/json"}
    return {
        "read": ("GET", "/stock/notebook", None, {}),
        "reserve": ("POST", "/reservations", b'{"sku":"notebook","units":2}', post),
        "reserve_again": ("POST", "/reservations", b'{"sku":"notebook","units":2}', post),
        "conflict": ("POST", "/reservations", b'{"sku":"notebook","units":2}', post),
        "validation": ("POST", "/reservations", b'{"sku":"","units":0}', post),
        "after": ("GET", "/stock/notebook", None, {}),
    }


def fixtures():
    json_header = {"Content-Type": "application/json"}
    return {
        "G01": {"app": "a7a", "witness": "nested context restore, overlap and disconnection",
                "cases": {"context": ("GET", "/context", None, {"x-request-id": "r1-check"}),
                          "without": ("GET", "/context", None, {})}},
        "G02": {"app": "a7a", "witness": "actual callback execution, use_cache=False and cache isolation",
                "cases": {name: ("GET", "/dependencies", None, {}) for name in ("first", "new_request")}},
        "G03": {"app": "a7b", "witness": "typed direct call, callback and state effects",
                "cases": {key: case for key, case in stock_cases().items() if key in ("read", "reserve", "after")}},
        "G04": {"app": "a7a", "witness": "filtering, Decimal and nested input represented by full response bytes",
                "cases": {name: ("POST", "/v1/items" + suffix, body.encode(), json_header)
                          for name, suffix, body in ORDER["GOOD"]}},
        "G05": {"app": "a7a", "witness": "validation and complete ordered error response",
                "cases": {**{name: ("POST", "/v1/items" + suffix, body.encode(), json_header)
                             for name, suffix, body in ORDER["MODEL_ERRORS"]},
                          **{name: ("POST", "/v1/items/bad", body, json_header) for name, body in ORDER["SYNTAX"]}}},
        "G06": {"app": "a7a", "witness": "acquisition, unwind, failed transfer and canceled request cleanup",
                "cases": {"normal": ("GET", "/lifetime", None, {}), "error": ("GET", "/lifetime-error", None, {})}},
        "G07": {"app": "a7b", "witness": "concurrent reservations, final state and independent cancellation",
                "cases": stock_cases()},
    }


def main():
    if sys.argv[1:2] == ["--serve"]:
        app, port = sys.argv[2:]
        if app == "a7a":
            ORDER["CONTEXT"]["serve"](A7A, int(port))
        else:
            ORDER["STOCK"]["serve"](A7B, int(port))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_a", type=Path)
    parser.add_argument("native_b", type=Path)
    parser.add_argument("rust_a", type=Path, help="practical Rust control for A7-A")
    parser.add_argument("--context-rust", type=Path, help="practical Rust control for G01 and G02")
    parser.add_argument("--validation-rust", type=Path, help="practical Rust control for G05")
    parser.add_argument("--lifetime-rust", type=Path, help="practical Rust control for G06")
    parser.add_argument("--rust-b", type=Path)
    parser.add_argument("--same-storage-a", type=Path)
    parser.add_argument("--same-storage-b", type=Path)
    parser.add_argument("--same-storage-a-gates", nargs="+", choices=["G01", "G02", "G04", "G05", "G06"], default=[])
    parser.add_argument("--same-storage-b-gates", nargs="+", choices=["G03", "G07"], default=[])
    parser.add_argument("--only-same-storage", action="store_true", help="compare only the selected shared-storage workloads")
    parser.add_argument("--gates", nargs="+", choices=fixtures().keys(), help="check only the specified workloads")
    parser.add_argument("--cpu", type=int, default=6)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if bool(args.same_storage_a) != bool(args.same_storage_a_gates) or bool(args.same_storage_b) != bool(args.same_storage_b_gates):
        parser.error("a shared-storage control and its replaced workload(s) must be supplied together")
    cpus = set(os.sched_getaffinity(0))
    assert args.cpu in cpus and not {0, 1, 2, 3} & cpus, cpus
    os.sched_setaffinity(0, {args.cpu})
    args.out.mkdir(parents=True)
    runners = {
        "a7a": {"native": (args.native_a, []), "practical": (args.rust_a, ["fastapi"]),
                "same_storage": (args.same_storage_a, [])},
        "a7b": {"native": (args.native_b, []), "practical": (args.rust_b, []),
                "same_storage": (args.same_storage_b, [])},
    }
    gates = {}
    for gate, work in fixtures().items():
        if args.gates and gate not in args.gates:
            continue
        if args.only_same_storage and gate not in (*args.same_storage_a_gates, *args.same_storage_b_gates):
            continue
        app, cases = work["app"], work["cases"]
        arms = {}
        with SERVER([sys.executable, __file__, "--serve", app], args.out / f"{gate}-cpython.log") as port:
            reference = {key: request(port, case) for key, case in cases.items()}
        for arm, (binary, options) in runners[app].items():
            if args.only_same_storage and arm == "practical":
                continue
            context_control = arm == "practical" and gate in ("G01", "G02") and args.context_rust is not None
            validation_control = arm == "practical" and gate == "G05" and args.validation_rust is not None
            lifetime_control = arm == "practical" and gate == "G06" and args.lifetime_rust is not None
            if context_control:
                binary, options = args.context_rust, []
            if validation_control:
                binary, options = args.validation_rust, []
            if lifetime_control:
                binary, options = args.lifetime_rust, []
            if arm == "same_storage" and binary is not None:
                restricted = args.same_storage_a_gates if app == "a7a" else args.same_storage_b_gates
                if gate not in restricted:
                    arms[arm] = {"status": "OUT_OF_SCOPE"}
                    continue
            if binary is None:
                arms[arm] = {"status": "MISSING"}
                continue
            command = [str(binary.resolve()), *options]
            if arm == "practical" and app == "a7a" and not (context_control or validation_control or lifetime_control):
                command = [sys.executable, "-c",
                           "import os,sys; os.execv(sys.argv[1], [*sys.argv[1:], '127.0.0.1'])", *command]
            with SERVER(command, args.out / f"{gate}-{arm}.log") as port:
                observed = {key: request(port, case) for key, case in cases.items()}
            differences = [key for key in cases if observed[key] != reference[key]]
            arms[arm] = {"status": "MISMATCH" if differences else "TCP_MATCH", "diff": differences,
                         "matched": len(cases) - len(differences), "elf": HASH(binary), "responses": observed}
        gates[gate] = {"app": app, "input": {key: [method, path, body.hex() if body is not None else None, headers]
                                          for key, (method, path, body, headers) in cases.items()},
                       "required_witness": work["witness"], "reference": reference, "arms": arms,
                       "timing_eligible": False}
        print(gate, " ".join(f"{arm}={row['status']}({row.get('matched', 0)}/{len(cases)})"
                             for arm, row in arms.items()), flush=True)
    (args.out / "controls.json").write_text(json.dumps(gates, indent=2) + "\n")


if __name__ == "__main__":
    main()
