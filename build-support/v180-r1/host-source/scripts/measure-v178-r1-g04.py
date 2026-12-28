"""Measure a qualified V178 component arm on its locked TCP workload."""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import random
import runpy
from statistics import median


MEASURE = runpy.run_path(str(Path(__file__).with_name("measure-v178-v177-service.py")))
HASH = MEASURE["hash_file"]
PAIRS = 30
REQUESTS = 8192
MIN_CPU_NS = 500_000_000


def corpus(control):
    oracle = {}
    cases = {}
    for name, (method, path, body, headers) in control["input"].items():
        assert (method == "POST" and headers == {"Content-Type": "application/json"}) or (
            method == "GET" and body is None and set(headers) <= {"x-request-id"}
        )
        expected = control["reference"][name]
        fields = expected["headers"]
        assert expected["status"] in (200, 409, 422) and fields["Allow"] is None
        cases[name] = {"path": path, "body": bytes.fromhex(body).decode() if body is not None else None,
                       "headers": headers}
        oracle[name] = {"status": expected["status"], "content_type": fields["Content-Type"],
                        "framework": fields["x-reference-framework"],
                        "body_sha256": sha256(bytes.fromhex(expected["body_hex"])).hexdigest()}
    return {"cases": cases, "oracle": oracle, "groups": {"mixed": list(cases)}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("controls", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--same-storage-evidence", type=Path)
    parser.add_argument("--gate", choices=["G01", "G02", "G04", "G05", "G06"], default="G04")
    parser.add_argument("--practical-evidence", type=Path)
    args = parser.parse_args()
    server_cpu, client_cpu = {
        "G01": (4, 6), "G02": (0, 2), "G04": (8, 10), "G05": (8, 10), "G06": (4, 6),
    }[args.gate]
    requests, concurrency = (12288, 16) if args.gate == "G01" else (REQUESTS, 1)
    assert os.sched_getaffinity(0) == {server_cpu, client_cpu}
    siblings = Path(f"/sys/devices/system/cpu/cpu{server_cpu}/topology/thread_siblings_list").read_text().strip()
    assert client_cpu not in {cpu for group in siblings.split(",")
                      for cpu in range(int(group.split("-")[0]), int(group.split("-")[-1]) + 1)}
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {client_cpu})
    args.out.mkdir(parents=True, exist_ok=False)
    control = json.loads(args.controls.read_bytes())[args.gate]
    comparator = "same_storage" if args.same_storage_evidence else "practical"
    comparison = "same-storage Rust" if args.same_storage_evidence else "practical Rust"
    for arm in ("native", comparator):
        assert control["arms"][arm]["status"] == "TCP_MATCH"
    assert HASH(args.rust) == control["arms"][comparator]["elf"]
    qualification = args.same_storage_evidence or args.practical_evidence
    if args.gate in ("G01", "G02", "G06") and not qualification:
        parser.error(f"{args.gate} requires qualifying callback trace evidence")
    if args.gate == "G05":
        assert len(control["reference"]) == 26
        assert all(case["status"] == 422 for case in control["reference"].values())
        assert HASH(args.candidate) == control["arms"]["native"]["elf"]
    if qualification:
        qualified = json.loads(qualification.read_bytes())
        assert qualified["gate"] == args.gate and qualified["status"] == "QUALIFIED"
        assert qualified["controls"] == HASH(args.controls)
        assert qualified["native_elf"] == HASH(args.candidate) == control["arms"]["native"]["elf"]
        assert qualified[f"{comparator}_elf"] == HASH(args.rust)
    workload = corpus(control)
    bins = {"native": args.candidate.resolve(), comparator: args.rust.resolve()}
    rng = random.Random(17800 + int(args.gate[1:]))
    arms = tuple(bins)
    schedule = [arms if rng.randrange(2) == 0 else arms[::-1] for _ in range(PAIRS)]
    protocol = {"gate": args.gate, "comparison": comparison, "paired_runs": PAIRS, "requests": requests,
                "concurrency": concurrency,
                "minimum_cpu_ns": MIN_CPU_NS, "cpu_efficiency_min": .90, "rss_max": 1.20,
                "cpus": [server_cpu, client_cpu], "stack_mib": 8, "network": "loopback", "kernel": os.uname().release,
                "controls": HASH(args.controls), "cases": list(workload["cases"]), "schedule": schedule,
                "elf": {arm: HASH(binary) for arm, binary in bins.items()}}
    if qualification:
        protocol["qualification"] = HASH(qualification)
    contract = args.out / "protocol.json"
    contract.write_text(json.dumps(protocol, indent=2) + "\n")
    raw = args.out / "samples.jsonl"
    pairs = []
    for index, order in enumerate(schedule):
        pair = {}
        for arm in order:
            v177_cli = arm == "practical" and args.gate == "G04"
            pair[arm] = MEASURE["measure"](bins[arm], ["fastapi"] if v177_cli else [],
                                          args.out / f"{index + 1:02d}-{arm}.log", workload, requests=requests,
                                          cpu=server_cpu, port_suffix=["127.0.0.1"] if v177_cli else [],
                                          concurrency=concurrency)
        pairs.append(pair)
        with raw.open("a") as stream:
            stream.write(json.dumps(pair, separators=(",", ":")) + "\n")
        if (index + 1) % 5 == 0:
            print(f"{args.gate} {comparison} {index + 1}/{PAIRS}", flush=True)
    cpu = MEASURE["upper_interval"]([row[comparator]["cpu_ns"] / row["native"]["cpu_ns"] for row in pairs])
    rss = MEASURE["upper_interval"]([row["native"]["peak_kib"] / row[comparator]["peak_kib"] for row in pairs])
    short = [[index + 1, arm] for index, row in enumerate(pairs)
             for arm, sample in row.items() if sample["cpu_ns"] < MIN_CPU_NS]
    result = {
        "gate": args.gate, "comparison": comparison, "short_samples": short,
        "cpu": {"interval": cpu, "verdict": "UNRESOLVED" if short else
                "PASS" if cpu[0] >= .90 else "FAIL" if cpu[1] < .90 else "UNRESOLVED"},
        "rss": {"interval": rss, "verdict": MEASURE["decision"](rss, 1.20)},
        "protocol": HASH(contract), "samples": HASH(raw),
        "median": {arm: {"cpu_ns_per_request": median(row[arm]["cpu_ns"] / requests for row in pairs),
                         "peak_kib": median(row[arm]["peak_kib"] for row in pairs)} for arm in bins},
    }
    (args.out / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
