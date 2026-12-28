"""Resolve V170 relative CPU measurements with one predeclared A/A then A/B run."""
import argparse
import math
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import save
from confirm_v169_r12 import ENVIRONMENT, condition, phase
from measure_v166_relative import read, sha


def freeze(relative, output):
    original = relative / "protocol.json"
    prior = read(original)
    reports = sorted(relative.glob("shard-*/results.json"))
    seen = set()
    pending = {}
    for report in reports:
        rows = read(report)
        assert rows["protocol_sha256"] == sha(original)
        for name, row in rows["cases"].items():
            assert name not in seen
            seen.add(name)
            if row.get("cpu", {}).get("verdict", "PASS") == "PASS":
                continue
            spec = prior["cases"][name]
            time = row["baseline_invocation_median_ns"]
            if time <= 0:
                continue
            pending[name] = {
                "input": spec["input"], "elf": spec["elf"],
                "groups": max(4, 4 * math.ceil(1_400_000_000 / time / 4)),
                "prior_result_sha256": row["samples_sha256"],
            }
    if seen != prior["cases"].keys():
        raise SystemExit("Complete the initial relative campaign before confirming unresolved cases")
    protocol = {
        "original_protocol_sha256": sha(original), "compiler_sha256": prior["compiler_sha256"],
        "baseline_compiler_sha256": prior["baseline_compiler_sha256"],
        "runner_sha256": sha(Path(__file__)), "cpu": prior["cpu"],
        "environment": ENVIRONMENT, "pairs_per_phase": 30,
        "target_ns_per_arm": 1_400_000_000, "floor_ns_per_arm": 1_000_000_000,
        "aa_floor": 1 / 1.05, "cases": pending,
        "initial_reports": {path.parent.name: sha(path) for path in reports},
    }
    output.mkdir()
    save(output / "protocol.json", protocol)
    print(f"Frozen {len(pending)} unresolved CPU cases for one confirmation")


def measure(output):
    protocol_path = output / "protocol.json"
    protocol = read(protocol_path)
    assert protocol["runner_sha256"] == sha(Path(__file__))
    cpu = protocol["cpu"]
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.update(ENVIRONMENT)
    summary = {"protocol_sha256": sha(protocol_path), "cases": {}}
    for name, spec in protocol["cases"].items():
        directory = output / name
        directory.mkdir(parents=True)
        with tempfile.TemporaryDirectory(dir="/measure") as scratch:
            apps = {}
            for arm, digest in (("baseline", "approved_sha256"), ("candidate", "candidate_sha256")):
                binary = Path(scratch) / arm
                shutil.copy2(spec["elf"][arm], binary)
                assert sha(binary) == spec["elf"][digest]
                apps[arm] = binary
            aa = phase({arm: apps["baseline"] for arm in apps}, spec, protocol, directory / "aa.jsonl", "aa")
            row = {"aa": aa, "verdict": "MEASUREMENT_UNRESOLVED"}
            if aa["cpu"]["candidate"]["verdict"] == "PASS":
                ab = phase(apps, spec, protocol, directory / "ab.jsonl", "ab")
                row.update(ab=ab, verdict=ab["cpu"]["candidate"]["verdict"])
            summary["cases"][name] = row
            save(output / "results.json", summary)
            print(name, "A/A", aa["cpu"], "A/B", row.get("ab", {}).get("cpu"), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("freeze", "measure"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--relative", type=Path)
    options = parser.parse_args()
    if options.stage == "freeze":
        assert options.relative
        freeze(options.relative, options.output)
    else:
        measure(options.output)


if __name__ == "__main__":
    main()
