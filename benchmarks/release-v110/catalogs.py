"""Qualified A8 mixed workloads and paired Native/Rust service measurements."""

from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import gzip
from http.client import HTTPConnection
from importlib import import_module
import json
import math
import os
from pathlib import Path
from random import Random
from statistics import median
import sys
import time

from harness import digest, dump, load, peak_rss, pin_pair, process_clock, server


REQUESTS = 8192
FIXED_REQUESTS = 1536
CLOSE = {"Connection": "close", "Host": "testserver", "Content-Type": "application/json"}
CARD_ROOT = "/api/v1/cards"
INITIAL_PRODUCTS = [
    dict(id=1, name="Phone", description="A smartphone", price=699.99, quantity=50),
    dict(id=2, name="Laptop", description="A powerful laptop", price=999.99, quantity=30),
    dict(id=3, name="Pen", description="A blue ink pen", price=1.99, quantity=100),
    dict(id=4, name="Table", description="A wooden table", price=199.99, quantity=20),
]


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


@dataclass(frozen=True)
class Case:
    method: str
    path: str
    status: int
    value: object = None
    input: bytes | None = None

    def run(self, port):
        conn = HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            conn.request(self.method, self.path, body=self.input, headers=CLOSE)
            response = conn.getresponse()
            body = response.read()
            observed = (response.status, response.getheader("Content-Type"), body)
            wanted = (self.status, "application/json",
                      b"" if self.status == 204 else encode(self.value))
            if observed != wanted:
                raise ValueError(f"{self.method} {self.path}: {observed!r} != {wanted!r}")
        finally:
            conn.close()


def error(kind, location, message, value, context=None):
    row = dict(type=kind, loc=location, msg=message, input=value)
    if context is not None:
        row["ctx"] = context
    return row


def cards_cycle(key):
    path = f"{CARD_ROOT}/{key}"
    original = dict(key=key, label="Blue", count=1)
    changed = dict(key=key, label="Green", count=3)
    initial = b'{"details":{"label":"Blue","note":"box"},"tags":["one","two"]}'
    replace = b'{"details":{"label":"Green"},"count":3}'
    invalid = {"detail": [
        error("string_too_short", ["body", "details", "label"],
              "String should have at least 2 characters", "x", {"min_length": 2}),
        error("greater_than_equal", ["body", "count"],
              "Input should be greater than or equal to 1", 0, {"ge": 1}),
    ]}
    return [
        Case("POST", path, 201, original, initial),
        Case("GET", path, 200, original),
        Case("POST", path, 409, {"detail": "card exists"}, initial),
        Case("POST", f"{CARD_ROOT}/bad-{key}", 422, invalid, b'{"details":{"label":"x"},"count":0}'),
        Case("PUT", path, 200, changed, replace),
        Case("GET", path, 200, changed),
        Case("DELETE", path, 204),
        Case("GET", path, 404, {"detail": "card not found"}),
    ]


def product_epoch(index):
    # One committed append at the start of each epoch. The 63 subsequent
    # requests see a deterministic list snapshot, even under concurrent load.
    def item(i):
        return dict(id=100 + i, name="Notebook", description="Lined", price=3.25, quantity=9)

    record = item(index)
    snapshot = INITIAL_PRODUCTS + [item(i) for i in range(index + 1)]
    invalid = {"detail": [
        error("float_parsing", ["body", "price"],
              "Input should be a valid number, unable to parse string as a number", "oops"),
        error("int_type", ["body", "quantity"], "Input should be a valid integer", None),
    ]}
    batch = [
        Case("GET", f"/products/{record['id']}", 200, record),
        Case("GET", "/products/1", 200, INITIAL_PRODUCTS[0]),
        Case("GET", "/products/9999", 200, {"error": "Product not found"}),
        Case("POST", "/products/", 422, invalid,
             b'{"id":8,"name":"Bad","description":"Bad","price":"oops","quantity":null}'),
        Case("GET", "/products/", 200, snapshot),
        Case("GET", "/", 200, "Hello world"),
    ]
    append = Case("POST", "/products/", 200, {"message": "Product created successfully", "product": record}, encode(record))
    return append, [batch[i % len(batch)] for i in range(63)], snapshot


def workload(app, total, lanes, submit, end):
    if app == "a8a":
        def lane(index):
            for cycle in range(index, total // 8, lanes):
                for offset, case in enumerate(cards_cycle(f"sample-{cycle}")):
                    submit(case, cycle * 8 + offset)

        with ThreadPoolExecutor(max_workers=lanes) as pool:
            list(pool.map(lane, range(lanes)))
        end(Case("GET", f"{CARD_ROOT}/summary", 200, {"size": 0}))
    else:
        with ThreadPoolExecutor(max_workers=lanes) as pool:
            for index in range(total // 64):
                create, rest, state = product_epoch(index)
                submit(create, index * 64)
                list(pool.map(lambda item: submit(item[1], index * 64 + item[0] + 1), enumerate(rest)))
        end(Case("GET", "/products/", 200, state))


def run_sample(command, app, log, cpu, n, lanes, rate=None):
    with server(command, log, cpu) as (port, pid):
        ns = process_clock(pid)
        before = time.clock_gettime_ns(ns)
        started = time.perf_counter_ns()
        events = [None] * n

        def request(case, index):
            due = started + index * 1_000_000_000 // rate if rate else time.perf_counter_ns()
            delay = due - time.perf_counter_ns()
            if delay > 0:
                time.sleep(delay / 1e9)
            try:
                case.run(port)
            except (ValueError, OSError) as error:
                events[index] = {"status": case.status, "error": str(error)}
            else:
                events[index] = {"status": case.status, "latency_ns": time.perf_counter_ns() - due}

        workload(app, n, lanes, request, lambda _: None)
        cpu_ns = time.clock_gettime_ns(ns) - before
        wall_ns = time.perf_counter_ns() - started
        rss = peak_rss(pid)
        state_error = None
        try:
            if app == "a8a":
                Case("GET", f"{CARD_ROOT}/summary", 200, {"size": 0}).run(port)
            else:
                Case("GET", "/products/", 200, product_epoch(n // 64 - 1)[2]).run(port)
        except (ValueError, OSError) as error:
            state_error = str(error)
    accepted = sorted(row["latency_ns"] for row in events if "latency_ns" in row)
    p95 = accepted[math.ceil(len(accepted) * 0.95) - 1] if accepted else None
    return dict(requests=n, valid=len(accepted), p95_ns=p95, wall_ns=wall_ns,
                cpu_ns=cpu_ns, rss_kib=rss, state_error=state_error, events=events)


def interval(values):
    seed = Random(1771501)
    distribution = sorted(median(seed.choices(values, k=len(values))) for _ in range(20000))
    return distribution[499], distribution[19499]


def judge(pairs, spec):
    def valid(row):
        return not row["state_error"] and row["valid"] == row["requests"]

    def speed(phases):
        rates = [record["valid"] * 1e9 / record["wall_ns"] for phase, record in phases.items()
                 if phase.startswith("sat") and valid(record)
                 and record["p95_ns"] <= spec["slo_ns"]]
        return max(rates, default=None)

    def cpu_ok(phases):
        row = phases["cpu"]
        return row["cpu_ns"] >= spec["min_cpu_ns"] and valid(row)

    checks = [
        ("cpu", lambda p: p["cpu"]["cpu_ns"] if cpu_ok(p) else None, "rust", 0.90, True),
        ("rss", lambda p: p["cpu"]["rss_kib"] if valid(p["cpu"]) else None, "native", 1.20, False),
        ("p95", lambda p: p["latency"]["p95_ns"] if valid(p["latency"]) else None, "native", 1.20, False),
        ("throughput", speed, "native", 0.90, True),
    ]
    gates = {}
    for metric, score, numerator, limit, higher in checks:
        denominator = "rust" if numerator == "native" else "native"
        values = [(score(pair[numerator]), score(pair[denominator])) for pair in pairs]
        bounds = interval([a / b for a, b in values]) if all(a and b for a, b in values) else None
        verdict = "UNRESOLVED"
        if bounds is not None:
            low, high = bounds
            passed = low >= limit if higher else high <= limit
            failed = high < limit if higher else low > limit
            verdict = "PASS" if passed else "FAIL" if failed else "UNRESOLVED"
        gates[metric] = {"interval": bounds, "limit": limit, "verdict": verdict}
    return gates


def serve_python(app, source, port):
    import asyncio
    import uvicorn

    sys.path.insert(0, str(Path(source).resolve()))
    module = import_module("main")
    original = module.create_catalog() if app == "a8a" else module.app
    serial = asyncio.Lock()

    async def guarded(scope, receive, send):
        if scope["type"] != "http":
            await original(scope, receive, send)
            return
        async with serial:
            await original(scope, receive, send)

    uvicorn.run(guarded, host="127.0.0.1", port=int(port), log_level="warning")


def main():
    if sys.argv[1:2] == ["serve"]:
        serve_python(*sys.argv[2:])
        return
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--mode", required=True, choices=("qualify", "paired"))
    parser.add_argument("--app", required=True, nargs="+", choices=("a8a", "a8b"))
    args = parser.parse_args()
    lock = load(args.stage / "v180/pyrustc-v180/evidence/prior/measurement-lock.json")
    server_cpu, client_cpu = lock["timing"]["cpus"]
    pin_pair(server_cpu, client_cpu)
    args.out.mkdir()
    assert lock["timing"]["pairs"] == 30
    pairs_order = [("native", "rust") if order == "native_first" else ("rust", "native")
                   for order in lock["timing"]["order"]]
    schedule = {"cpu": (REQUESTS, 4), "latency": (FIXED_REQUESTS, 16, 512)}
    schedule.update({f"sat{lanes}": (REQUESTS, lanes) for lanes in (1, 4, 16)})
    for app in args.app:
        out = args.out / app
        out.mkdir()
        binaries = {"native": args.stage / app, "rust": args.stage / "rust-a8"}
        commands = dict(native=[binaries["native"], "--listen", "127.0.0.1:{port}"],
                        rust=[binaries["rust"], app, "{port}"],
                        cpython=[sys.executable, "-B", __file__, "serve", app,
                                 args.stage / "apps" / app, "{port}"])
        identity = {arm: digest(binary) for arm, binary in binaries.items()}
        dump(out / "protocol.json", {"mode": args.mode, "app": app, "runner": digest(__file__),
                                     "binaries": identity, "order": pairs_order, "phases": schedule,
                                     "cpus": [server_cpu, client_cpu], "pair_count": len(pairs_order),
                                     "min_cpu_ns": 500_000_000, "slo_ns": 25_000_000})
        if args.mode == "qualify":
            rows = {}
            for arm, command in commands.items():
                row = run_sample(command, app, out / f"{arm}.log", server_cpu, 128, 4, 512)
                rows[arm] = row
                print(f"{app} {arm} qualification: {row['valid']}/{row['requests']}", flush=True)
            dump(out / "qualification.json", rows)
            assert all(row["valid"] == row["requests"] and not row["state_error"] for row in rows.values())
            continue
        certificates = args.stage / "a8-qualification" / app
        certificate = load(certificates / "qualification.json")
        assert load(certificates / "protocol.json")["runner"] == digest(__file__)
        assert load(certificates / "protocol.json")["binaries"] == identity
        assert all(row["valid"] == row["requests"] and not row["state_error"] for row in certificate.values())
        pairs = []
        with gzip.open(out / "samples.jsonl.gz", "xt", encoding="utf-8") as raw:
            for index, order in enumerate(pairs_order, 1):
                pair = {}
                for arm in order:
                    seen = {}
                    phases = {}
                    for phase, condition in schedule.items():
                        if condition not in seen:
                            seen[condition] = run_sample(commands[arm], app,
                                out / f"{index:02}-{arm}-{phase}.log", server_cpu, *condition)
                            raw.write(json.dumps({"round": index, "arm": arm, "phase": phase,
                                                  "data": seen[condition]}) + "\n")
                        phases[phase] = {key: value for key, value in seen[condition].items() if key != "events"}
                    pair[arm] = phases
                    raw.flush()
                pairs.append(pair)
                print(f"{app} {index}/30", flush=True)
        assert identity == {arm: digest(binary) for arm, binary in binaries.items()}
        result = judge(pairs, {"slo_ns": 25_000_000, "min_cpu_ns": 500_000_000})
        dump(out / "results.json", {"gates": result, "samples": digest(out / "samples.jsonl.gz")})
        print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
