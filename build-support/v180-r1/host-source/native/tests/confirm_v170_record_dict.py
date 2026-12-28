"""Confirm selected exploratory CPU results without changing their inputs or ELFs."""
import argparse
import math
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import save
from confirm_v169_r12 import ENVIRONMENT, condition, phase
from measure_v166_relative import read, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--case", action="append", required=True)
    parser.add_argument("--cpu", type=int, required=True)
    args = parser.parse_args()
    built_path = args.suite / "built.json"
    screen_path = args.suite / "exploratory/results.json"
    built, trials = read(built_path), read(screen_path)
    assert trials["built_sha256"] == sha(built_path) and "after" in trials
    assert len(args.case) == len(set(args.case)) and set(args.case) <= built["cases"].keys()
    os.sched_setaffinity(0, {args.cpu})
    assert condition(args.cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.update(ENVIRONMENT)

    target_ns = 1_400_000_000
    cases = {}
    for name in args.case:
        signals = trials["cases"][name]["median_net_cpu_ns"]
        shortest = min(signals.values())
        assert shortest > 100_000
        # Six arm orders, each paired with both full/zero input orders.
        cycle = 12
        cases[name] = {**built["cases"][name], "groups": cycle * math.ceil(target_ns / shortest / cycle)}
    args.output.mkdir()
    protocol = {
        "compiler_sha256": built["compiler_sha256"], "built_sha256": sha(built_path),
        "exploratory_results_sha256": sha(screen_path), "runner_sha256": sha(Path(__file__)),
        "cpu": args.cpu, "pairs_per_phase": 30, "target_ns_per_arm": target_ns,
        "floor_ns_per_arm": 1_000_000_000, "cases": cases,
    }
    protocol_path = args.output / "protocol.json"
    save(protocol_path, protocol)
    results = {"protocol_sha256": sha(protocol_path), "cases": {}}
    for name, spec in cases.items():
        with tempfile.TemporaryDirectory(dir="/measure") as tmp:
            staged = {}
            for arm, digest in spec["elfs"].items():
                staged[arm] = Path(tmp) / arm
                shutil.copy2(args.suite / name / arm, staged[arm])
                assert sha(staged[arm]) == digest
            raw = args.output / f"{name}.jsonl"
            results["cases"][name] = phase(staged, spec, protocol, raw, "pop")
            assert all(sha(staged[arm]) == digest for arm, digest in spec["elfs"].items())
        save(args.output / "results.json", results)
        print(name, results["cases"][name]["cpu"], flush=True)


if __name__ == "__main__":
    main()
