"""Qualify and measure G03/G07 with identical stock effects in every arm."""

import argparse
from collections import Counter
from hashlib import sha256
from importlib.metadata import version
from itertools import permutations
import json
import math
import os
from pathlib import Path
import platform
import random
import runpy
from statistics import median
import sys
import time


HERE = Path(__file__).resolve().parent
MEASURE = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))
VERIFY = runpy.run_path(str(HERE / "verify-v178-r1-controls.py"))
HASH = MEASURE["hash_file"]
PAIRS = 30
CONFIRMATION_ROUNDS = 42
REQUESTS = 8192
MIN_CPU_NS = 500_000_000
GET = ("GET", "/stock/notebook", None, {})


def post(body):
    return "POST", "/reservations", body, {"Content-Type": "application/json"}


PATTERNS = {
    "G03": [(GET, 200, 0), (post(b'{"sku":"notebook","units":1}'), 201, 1)],
    "G07": [(GET, 200, 0), (post(b'{"sku":"notebook","units":1}'), 201, 1),
            (post(b'{"sku":"notebook","units":8192}'), 409, 0),
            (post(b'{"sku":"","units":0}'), 422, 0)],
}


def observe_stock(response, expected):
    assert response["status"] == 200
    assert json.loads(bytes.fromhex(response["body_hex"])) == {"sku": "notebook", "available": expected}


def verified_corpus(port, gate, initial):
    cases, oracle = {}, {}
    stock = initial
    for index in range(REQUESTS):
        label = str(index)
        case, expected, consumed = PATTERNS[gate][index % len(PATTERNS[gate])]
        actual = VERIFY["request"](port, case)
        assert actual["status"] == expected, (label, actual)
        stock -= consumed
        if expected == 200:
            observe_stock(actual, stock)
        if expected == 201:
            assert json.loads(bytes.fromhex(actual["body_hex"])) == {
                "sku": "notebook", "reserved": 1, "remaining": stock, "visits": [1, 1, 2],
            }
        _, path, body, headers = case
        cases[label] = {"path": path, "body": body.decode() if body is not None else None, "headers": headers}
        oracle[label] = {"status": expected, "content_type": actual["headers"]["Content-Type"],
                         "framework": actual["headers"]["x-reference-framework"],
                         "body_sha256": sha256(bytes.fromhex(actual["body_hex"])).hexdigest()}
    assert stock == 0
    final = VERIFY["request"](port, GET)
    observe_stock(final, stock)
    return {"cases": cases, "oracle": oracle, "final_stock": stock}


def exercise(binary, log, workload, initial, timed, server_cpu):
    with MEASURE["server"](binary, [], log, cpu=server_cpu) as (port, pid):
        observe_stock(VERIFY["request"](port, GET), initial)
        if timed:
            time.sleep(1.1)
        before = MEASURE["cpu_times"](pid)
        start = time.perf_counter_ns()
        latencies = [MEASURE["exchange"](port, label, workload) for label in workload["cases"]]
        wall = time.perf_counter_ns() - start
        after = MEASURE["cpu_times"](pid)
        assert before.keys() == after.keys()
        peak = next(line.split()[1] for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                    if line.startswith("VmHWM:"))
        observe_stock(VERIFY["request"](port, GET), workload["final_stock"])
    return {"cpu_ns": sum(after[tid] - before[tid] for tid in before), "peak_kib": int(peak), "wall_ns": wall,
            "p95_ns": sorted(latencies)[math.ceil(REQUESTS * .95) - 1]}


def main():
    if sys.argv[1:2] == ["--serve"]:
        VERIFY["ORDER"]["STOCK"]["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("practical", type=Path)
    parser.add_argument("--gate", choices=PATTERNS, required=True)
    parser.add_argument("--qualification", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--comparator", choices=["practical", "same_storage", "confirmation"])
    parser.add_argument("--server-cpu", choices=[0, 4, 8], type=int, default=0)
    args = parser.parse_args()
    server_cpu, client_cpu = args.server_cpu, args.server_cpu + 2
    assert os.sched_getaffinity(0) == {server_cpu, client_cpu} and sorted(os.listdir("/sys/class/net")) == ["lo"]
    siblings = Path(f"/sys/devices/system/cpu/cpu{server_cpu}/topology/thread_siblings_list").read_text().strip()
    assert client_cpu not in {cpu for group in siblings.split(",")
                     for cpu in range(int(group.split("-")[0]), int(group.split("-")[-1]) + 1)}
    os.sched_setaffinity(0, {client_cpu})
    build = args.fixture / "build.json"
    metadata = json.loads(build.read_bytes())
    initial = REQUESTS // len(PATTERNS[args.gate])
    assert metadata["initial_stock"] == initial
    os.environ["PYR_A7B_BENCHMARK_INITIAL"] = str(initial)
    bins = {"native": args.fixture / "native", "same_storage": args.fixture / "same_storage", "practical": args.practical}
    hashes = {arm: HASH(binary) for arm, binary in bins.items()}
    assert all(hashes[arm] == digest for arm, digest in metadata["elf"].items())
    source = args.fixture / "stock_reservation"
    assert all(HASH(source / path) == digest for path, digest in metadata["sources"].items())
    directory = args.qualification
    receipt, corpus = directory / "qualification.json", directory / "corpus.json"
    if args.comparator is None:
        assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
        directory.mkdir(parents=True)
        with VERIFY["SERVER"]([sys.executable, __file__, "--serve", str(source)], directory / "cpython.log") as port:
            observe_stock(VERIFY["request"](port, GET), initial)
            workload = verified_corpus(port, args.gate, initial)
        for arm, binary in bins.items():
            exercise(binary.resolve(), directory / f"{arm}.log", workload, initial, False, server_cpu)
            print(f"{args.gate} {arm}: {REQUESTS}/{REQUESTS} TCP replies and final stock matched", flush=True)
        corpus.write_text(json.dumps(workload, separators=(",", ":")) + "\n")
        receipt.write_text(json.dumps({"gate": args.gate, "fixture": HASH(build), "elf": hashes, "wire": HASH(corpus),
                                       "initial_stock": initial, "final_stock": workload["final_stock"],
                                       "statuses": Counter(item["status"] for item in workload["oracle"].values())}, indent=2) + "\n")
        return
    qualified = json.loads(receipt.read_bytes())
    assert qualified["gate"] == args.gate and qualified["elf"] == hashes
    assert qualified["fixture"] == HASH(build) and qualified["wire"] == HASH(corpus)
    workload = json.loads(corpus.read_bytes())
    args.out.mkdir(parents=True)
    rng = random.Random(17800 + int(args.gate[1:]))
    if args.comparator == "confirmation":
        assert metadata["link_flags"] == ["-Wl,--gc-sections"]
        arms = ("native", "practical", "same_storage")
        rounds = CONFIRMATION_ROUNDS
        order = list(permutations(arms)) * (rounds // 6)
        random.Random(178600 + int(args.gate[1:])).shuffle(order)
    else:
        arms = ("native", args.comparator)
        rounds = PAIRS
        order = [arms if rng.randrange(2) == 0 else arms[::-1] for _ in range(rounds)]
    protocol = args.out / "protocol.json"
    protocol.write_text(json.dumps({"gate": args.gate, "elf": {arm: hashes[arm] for arm in arms},
                                    "qualification": HASH(receipt), "requests": REQUESTS, "pairs": rounds,
                                    "mode": args.comparator, "decision": "Use only this batch, with no additional samples",
                                    "schedule": order, "cpus": [server_cpu, client_cpu], "stack_mib": 8, "network": "loopback",
                                    "kernel": os.uname().release, "concurrency": 1,
                                    "initial_stock": initial, "final_stock": workload["final_stock"],
                                    "statuses": qualified["statuses"], "initialization_in_cpu": False,
                                    "initialization_in_peak_rss": True, "minimum_cpu_ns": MIN_CPU_NS,
                                    "cpu_efficiency_min": .90, "rss_max": 1.20}, indent=2) + "\n")
    raw = args.out / "samples.jsonl"
    pairs = []
    for index, schedule in enumerate(order, 1):
        pair = {arm: exercise(bins[arm].resolve(), args.out / f"{index:02d}-{arm}.log", workload, initial, True, server_cpu)
                for arm in schedule}
        pairs.append(pair)
        with raw.open("a") as stream:
            stream.write(json.dumps(pair, separators=(",", ":")) + "\n")
        if index % 5 == 0:
            print(f"{args.gate} {args.comparator} {index}/{rounds}", flush=True)
    protocol_digest = HASH(protocol)
    samples_digest = HASH(raw)
    for other in arms[1:]:
        bounds = MEASURE["upper_interval"]([row[other]["cpu_ns"] / row["native"]["cpu_ns"] for row in pairs])
        rss = MEASURE["upper_interval"]([row["native"]["peak_kib"] / row[other]["peak_kib"] for row in pairs])
        compared = ("native", other)
        short = [[index, arm] for index, row in enumerate(pairs, 1) for arm in compared
                 if row[arm]["cpu_ns"] < MIN_CPU_NS]
        result = {"gate": args.gate, "comparison": other, "protocol": protocol_digest, "samples": samples_digest,
                  "short_samples": short,
                  "cpu": {"interval": bounds, "verdict": "UNRESOLVED" if short else
                          "PASS" if bounds[0] >= .90 else "FAIL" if bounds[1] < .90 else "UNRESOLVED"},
                  "rss": {"interval": rss, "verdict": MEASURE["decision"](rss, 1.20)},
                  "median": {arm: {"cpu_ns_per_request": median(row[arm]["cpu_ns"] / REQUESTS for row in pairs),
                                   "peak_kib": median(row[arm]["peak_kib"] for row in pairs)} for arm in compared}}
        name = f"results-{other}.json" if args.comparator == "confirmation" else "results.json"
        (args.out / name).write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
