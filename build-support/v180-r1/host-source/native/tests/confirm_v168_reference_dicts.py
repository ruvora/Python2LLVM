"""Take one predefined confirmation batch for uncertain V168 CPU intervals."""

import argparse
from pathlib import Path
import shutil

from benchmark import save, summarize
from benchmark_reference_dicts import digest
from measure_v166_relative import read
import stabilize_reference_dicts as suite


def as_grouped(root, label, name, record):
    if label != "core":
        return record
    apps = {"native": [root / "core" / name],
            "indexmap": [root / "core/control/target/release/reference-dict-control", name],
            "matched": [root / "core" / f"{name}-matched", name]}
    count = record["input"]
    samples = [{"cpu": [{arm: {n: row[arm][n] for n in ("0", str(count))} for arm in apps}]}
               for row in record["samples"]]
    return {**record, "count": count, "groups": 1, "samples": samples,
            "apps": {arm: list(map(str, argv)) for arm, argv in apps.items()}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    options = parser.parse_args()
    root = options.candidate.resolve()
    compiler = root / "pyrustc-native"
    planned = []
    for label in ("core", "new", "cross", "error"):
        prior_file = root / label / "results.json"
        prior = read(prior_file)
        cases = {}
        for name, record in prior["cases"].items():
            uncertain = [arm for arm in ("indexmap", "matched")
                         if record[arm]["cpu"]["verdict"] == "MEASUREMENT_UNRESOLVED"
                         and "ci95" in record[arm]["cpu"]]
            if uncertain:
                cases[name] = (as_grouped(root, label, name, record), uncertain)
        if cases:
            planned.append((label, prior_file, cases))
    base = root / "confirmation"
    base.mkdir(exist_ok=True)
    plan_path = base / "plan.json"
    plan = {
        "compiler_sha256": digest(compiler),
        "additional_pairs": 15,
        "groups": {label: {"previous_results_sha256": digest(file),
                           "cases": {name: arms for name, (_, arms) in cases.items()}}
                   for label, file, cases in planned},
    }
    if plan_path.exists():
        assert read(plan_path) == plan, "the existing confirmation uses different measurements"
    else:
        save(plan_path, plan)
    for label, file, cases in planned:
        prior = read(file)
        out = base / label
        out.mkdir(exist_ok=True)
        probe = out / "peak-rss"
        if not probe.exists():
            shutil.copy2(root / label / "peak-rss", probe)
        protocol_path = out / "protocol.json"
        protocol = {
            "pairs": 15, "cpu": prior["cpu"],
            "compiler_sha256": digest(compiler), "harness_sha256": digest(Path(suite.__file__)),
            "net_cpu_floor_ns": prior["net_cpu_floor_ns"],
            "cases": {name: {key: record[key] for key in ("apps", "elfs", "count", "groups")}
                      for name, (record, _) in cases.items()},
        }
        if protocol_path.exists():
            assert read(protocol_path) == protocol
        else:
            save(protocol_path, protocol)
        second_path = out / "results.json"
        if not second_path.exists():
            suite.measure(out, compiler, prior["cpu"])
        second = read(second_path)
        assert second["protocol_sha256"] == digest(protocol_path) and set(second["cases"]) == set(cases)
        pooled = {}
        for name, (record, arms) in cases.items():
            count = str(record["count"])
            samples = record["samples"] + second["cases"][name]["samples"]
            for arm in arms:
                net = [[sum(run[key][count]["cpu_ns"] - run[key]["0"]["cpu_ns"]
                            for run in pair["cpu"]) for key in ("native", arm)]
                       for pair in samples]
                result = {"verdict": "MEASUREMENT_UNRESOLVED"}
                if min(min(times) for times in net) >= prior["net_cpu_floor_ns"]:
                    result = summarize([control / native for native, control in net], 0.90, True)
                pooled.setdefault(name, {})[arm] = {
                    "cpu": result, "paired_samples": len(samples),
                }
        save(out / "pooled.json", pooled)


if __name__ == "__main__":
    main()
