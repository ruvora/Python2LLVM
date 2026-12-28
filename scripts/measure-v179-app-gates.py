"""Measure one frozen V179 workload without changing the units or gate criteria."""

from argparse import ArgumentParser
import json
import os
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
P = runpy.run_path(str(HERE / "pilot-v179-service.py"))
Q = P["Q"]
STATS = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))


def load(path):
    return json.loads(path.read_bytes())


def qualification(lock, original, amended):
    base = original / "qualification.json"
    updated = amended / "qualification.json"
    assert Q["sha"](base) == lock["inputs"]["qualification"]
    before, after = load(base), load(updated)
    for field in ("sources", "baseline", "corpus", "oracle", "verdicts", "wire"):
        assert before[field] == after[field], field
    assert before["elf"]["native"] == after["elf"]["native"] == lock["inputs"]["elf"]["native"]
    assert before["elf"]["rust"]["a7b"] == after["elf"]["rust"]["a7b"] == lock["inputs"]["elf"]["rust"]["a7b"]
    assert all(verdict == "MATCH" for row in after["verdicts"].values() for verdict in row.values())
    path = amended / "cpython-wire.json"
    assert Q["sha"](path) == after["wire"]["cpython"]
    return after, load(path)


def conditions(spec):
    fixed = spec["fixed_latency"]
    cpu = spec["cpu_rss"]
    rate = spec["saturation"]
    requested = {
        "latency": (fixed["requests"], fixed["max_outstanding"], fixed["rate_rps"]),
        "cpu_rss": (cpu["requests"], cpu["max_outstanding"], None),
    }
    requested.update({f"saturation_{workers}": (rate["requests_per_level"], workers, None)
                      for workers in rate["concurrency_levels"]})
    return requested


def score(data, spec):
    main = data["cpu_rss"]
    latency = data["latency"]
    ceiling = spec["saturation"]["max_p95_ns"]
    eligible = {
        phase: record["throughput_rps"]
        for phase, record in data.items() if phase.startswith("saturation_")
        and record["valid"] == record["requests"] and record["latency"]["p95_ns"] <= ceiling
    }
    return {
        "cpu_ok": main["valid"] == main["requests"] and main["cpu_ns"] >= spec["cpu_rss"]["minimum_process_cpu_ns"],
        "rss_ok": main["valid"] == main["requests"],
        "latency_ok": latency["valid"] == latency["requests"],
        "cpu_per_request": main["cpu_ns"] / main["requests"],
        "peak_rss_kib": main["rss_kib"],
        "p95_ns": latency["latency"]["p95_ns"] if latency["latency"] is not None else None,
        "peak_eligible_throughput": max(eligible.values(), default=None),
        "eligible_levels": eligible,
    }


def verdicts(pairs, limits):
    summary = {}
    metrics = (
        ("cpu", "cpu_per_request", "cpu_ok", "cpu_efficiency_lower", True),
        ("rss", "peak_rss_kib", "rss_ok", "rss_ratio_upper", False),
        ("p95", "p95_ns", "latency_ok", "p95_ratio_upper", False),
        ("throughput", "peak_eligible_throughput", None, "throughput_ratio_lower", True),
    )
    for name, field, eligible, limit_name, higher in metrics:
        threshold = limits[limit_name]
        if any(any(row[field] is None or row[field] <= 0 or (eligible and not row[eligible])
                   for row in pair.values()) for pair in pairs):
            summary[name] = {"interval": None, "limit": threshold, "verdict": "UNRESOLVED"}
            continue
        numer, denom = ("rust", "native") if name == "cpu" else ("native", "rust")
        low, high = STATS["upper_interval"]([pair[numer][field] / pair[denom][field] for pair in pairs])
        passed = low >= threshold if higher else high <= threshold
        failed = high < threshold if higher else low > threshold
        summary[name] = {"interval": [low, high], "limit": threshold,
                         "verdict": "PASS" if passed else "FAIL" if failed else "UNRESOLVED"}
    return summary


def sample(arm, args, gate, spec, wire, sequence, options, cpu, label):
    unique = {}
    records = {}
    for phase, condition in sequence.items():
        if condition not in unique:
            log = args.out / f"{label}-{arm}-{phase}.log"
            unique[condition] = P["measure"](arm, gate, options, wire, condition, log, cpu, retain_requests=True)
        records[phase] = unique[condition]
    return records


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("gate")
    parser.add_argument("lock", type=Path)
    parser.add_argument("original_qualification", type=Path)
    parser.add_argument("corrected_qualification", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--a3-qualification", type=Path)
    parser.add_argument("--app08-matched-hold", type=Path)
    args = parser.parse_args()
    lock = load(args.lock)
    after, wire = qualification(lock, args.original_qualification, args.corrected_qualification)
    assert not args.app08_matched_hold or (args.a3_qualification and args.gate == "APP08")
    if args.a3_qualification:
        assert args.gate in ("APP01", "APP02", "APP03", "APP04", "APP08", "APP09")
        qualified = load(args.a3_qualification / "qualification.json")
        assert qualified.get("a3_candidate")
        for field in ("sources", "baseline", "corpus", "oracle", "verdicts", "wire", "stream_pressure"):
            assert after[field] == qualified[field], field
        assert qualified["elf"]["native"]["a7b"] == after["elf"]["native"]["a7b"]
        expected_rust = after["elf"]["rust"].copy()
        if args.app08_matched_hold:
            fixture = load(args.app08_matched_hold)
            assert fixture["original_rust"] == expected_rust["a7a"]
            assert fixture["hold_before_first_and_later_chunks_ms"] == 300
            assert fixture["matched_source"] == Q["sha"](args.app08_matched_hold.with_name("v179_a7a_rust.rs"))
            expected_rust["a7a"] = fixture["matched_rust"]
        assert qualified["elf"]["rust"] == expected_rust
        after = qualified
    assert lock["inputs"]["baseline"] == Q["sha"](Q["BASELINE"]) == after["baseline"]
    assert all(Q["sha"](ROOT / path) == sha for path, sha in after["sources"].items())
    for arm, bins in (
        ("native", {app: args.native / app / "app" for app in ("a7a", "a7b")}),
        ("rust", {app: args.rust / app for app in ("a7a", "a7b")}),
    ):
        assert {app: Q["sha"](binary) for app, binary in bins.items()} == after["elf"][arm]
    cpu, load_cpu = lock["timing"]["cpus"]
    assert os.sched_getaffinity(0) == {cpu, load_cpu} and sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {load_cpu})
    spec = lock["workloads"][args.gate]
    sequence = conditions(spec)
    state = spec.get("state")
    options = {"native": args.native, "rust": args.rust, "stock": ROOT / state["fixture"] if state else None,
               "initial": state["initial_stock"] if state else None}
    if state:
        assert Q["sha"](options["stock"] / "native") == state["native"]
        manifest = options["stock"] / "build.json"
        assert Q["sha"](manifest) == state["metadata"]
        for filename, digest in load(manifest)["sources"].items():
            assert Q["sha"](options["stock"] / "stock_reservation" / filename) == digest
    args.out.mkdir()
    schedule = [("native", "rust") if order == "native_first" else ("rust", "native") for order in lock["timing"]["order"]]
    assert len(schedule) == lock["timing"]["pairs"] == 30
    protocol = args.out / "protocol.json"
    Q["dump"](protocol, {"gate": args.gate, "lock": Q["sha"](args.lock),
                         "parent_qualification": Q["sha"](args.original_qualification / "qualification.json"),
                         "termination_order_requalification": Q["sha"](args.corrected_qualification / "qualification.json"),
                         "elf": after["elf"], "stock_fixture": state, "conditions": sequence,
                         "same_condition_reuse": "CPU/RSS and one saturation level use the same arm execution",
                         "cpus": [cpu, load_cpu], "schedule": schedule, "runner": Q["sha"](__file__),
                         **({"a3_qualification": Q["sha"](args.a3_qualification / "qualification.json")}
                            if args.a3_qualification else {}),
                         **({"app08_matched_hold": Q["sha"](args.app08_matched_hold)}
                            if args.app08_matched_hold else {}),
                         "load_harness": Q["sha"](HERE / "pilot-v179-service.py")})
    raw = args.out / "samples.jsonl"
    with raw.open("x", encoding="utf-8") as stream:
        for index, order in enumerate(schedule, 1):
            for arm in order:
                records = sample(arm, args, args.gate, spec, wire, sequence, options, cpu, f"{index:02d}")
                stream.write(json.dumps({"round": index, "arm": arm, "phases": records}, separators=(",", ":")) + "\n")
                stream.flush()
            if index % 5 == 0:
                print(f"{args.gate} {index}/30", flush=True)
        cp = sample("cpython", args, args.gate, spec, wire, sequence, options, cpu, "reference")
        stream.write(json.dumps({"arm": "cpython", "phases": cp, "classification": "informational"}) + "\n")
    scored = []
    with raw.open(encoding="utf-8") as stream:
        for index, order in enumerate(schedule, 1):
            pair = {}
            for arm in order:
                recorded = json.loads(next(stream))
                assert recorded["round"] == index and recorded["arm"] == arm
                pair[arm] = score(recorded["phases"], spec)
            scored.append(pair)
    result = {"gate": args.gate, "protocol": Q["sha"](protocol), "samples": Q["sha"](raw),
              "gates": verdicts(scored, lock["limits"]), "paired": scored,
              "cpython_informational": score(cp, spec)}
    Q["dump"](args.out / "results.json", result)
    print(json.dumps(result["gates"]), flush=True)


if __name__ == "__main__":
    main()
