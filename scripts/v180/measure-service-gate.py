"""Apply the frozen V179 service protocol to one V180 public-build workload."""

from argparse import ArgumentParser
import json
import os
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parent
V179 = ROOT / "target/native-v179"
M = runpy.run_path(str(HERE / "measure-v179-app-gates.py"))
P = M["P"]
Q = M["Q"]
load = M["load"]


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("gate", choices=[f"APP{number:02}" for number in range(1, 10)])
    parser.add_argument("candidate", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    frozen = V179 / "r1/frozen"
    lock_path = frozen / "evidence/measurement-lock.json"
    assert Q["sha"](lock_path) == load(frozen / "freeze.json")["artifacts"]["evidence/measurement-lock.json"]
    lock = load(lock_path)
    spec = lock["workloads"][args.gate]
    qualified_path = frozen / "evidence/qualification.json"
    assert Q["sha"](qualified_path) == load(frozen / "freeze.json")["artifacts"]["evidence/qualification.json"]
    qualified = load(qualified_path)
    wire_path = V179 / "a3/s03-s04-qualification-01/cpython-wire.json"
    assert Q["sha"](wire_path) == qualified["wire"]["cpython"]
    wire = load(wire_path)
    assert all(Q["sha"](ROOT / path) == expected for path, expected in qualified["sources"].items())

    rust = V179 / "a1/controls-v3"
    if args.gate == "APP08":
        rust = V179 / "a3/s04-host-01/matched-hold"
        hold = load(frozen / "evidence/app08-fixture.json")
        assert hold["hold_before_first_and_later_chunks_ms"] == 300
        assert Q["sha"](rust / "a7a") == hold["matched_rust"]
    else:
        assert Q["sha"](rust / "a7a") == qualified["elf"]["rust"]["a7a"]
    assert Q["sha"](rust / "a7b") == qualified["elf"]["rust"]["a7b"]

    state = spec.get("state")
    options = {"native": args.candidate, "rust": rust,
               "stock": args.candidate / f"stock-{state['initial_stock']}" if state else None,
               "initial": state["initial_stock"] if state else None}
    if state:
        baseline_fixture = ROOT / state["fixture"]
        manifest = baseline_fixture / "build.json"
        assert Q["sha"](manifest) == state["metadata"]
        sources = options["stock"] / "stock_reservation"
        assert all(Q["sha"](sources / name) == expected for name, expected in load(manifest)["sources"].items())
    native_binary = options["stock"] / "native" if state else args.candidate / "a7a/app"
    reference_binary = rust / ("a7b" if state else "a7a")
    native_identity = Q["sha"](native_binary)
    cpus = lock["timing"]["cpus"]
    assert os.sched_getaffinity(0) == set(cpus) and os.listdir("/sys/class/net") == ["lo"]
    assert "PYRUSTC_HTTP_LOG" not in os.environ
    os.sched_setaffinity(0, {cpus[1]})

    conditions = M["conditions"](spec)
    schedule = [("native", "rust") if order == "native_first" else ("rust", "native")
                for order in lock["timing"]["order"]]
    assert len(schedule) == 30 and schedule.count(("native", "rust")) == 15
    # APP06 uses the V179-approved two-reset sample for CPU resolution.
    confirm_cpu = args.gate == "APP06"
    args.out.mkdir()
    Q["dump"](args.out / "protocol.json", {"gate": args.gate, "lock": Q["sha"](lock_path),
        "native": native_identity, "rust": Q["sha"](reference_binary), "cpus": cpus,
        "conditions": conditions, "schedule": schedule, "cpu_resets_per_arm": 2 if confirm_cpu else 1})
    paired = []
    raw_path = args.out / "samples.jsonl"
    with raw_path.open("x", encoding="utf-8") as raw:
        for number, order in enumerate(schedule, 1):
            pair = {}
            for arm in order:
                records = M["sample"](arm, args, args.gate, spec, wire, conditions, options, cpus[0], f"{number:02d}")
                score = M["score"](records, spec)
                if confirm_cpu:
                    extra = P["measure"](arm, args.gate, options, wire, conditions["cpu_rss"],
                        args.out / f"{number:02d}-{arm}-cpu-reset.log", cpus[0], retain_requests=True)
                    first = records["cpu_rss"]
                    time = first["cpu_ns"] + extra["cpu_ns"]
                    requests = first["requests"] + extra["requests"]
                    score["cpu_per_request"] = time / requests
                    score["cpu_ok"] = (time >= spec["cpu_rss"]["minimum_process_cpu_ns"]
                                       and first["valid"] + extra["valid"] == requests)
                    records["cpu_reset"] = extra
                pair[arm] = score
                raw.write(json.dumps({"round": number, "arm": arm, "phases": records, "score": score}) + "\n")
                raw.flush()
            paired.append(pair)
            if number % 5 == 0:
                print(f"{args.gate} {number}/30", flush=True)
    assert Q["sha"](native_binary) == native_identity
    gates = M["verdicts"](paired, lock["limits"])
    Q["dump"](args.out / "results.json", {"gate": args.gate, "samples": Q["sha"](raw_path),
        "gates": gates, "paired": paired})
    print(json.dumps(gates), flush=True)


if __name__ == "__main__":
    main()
