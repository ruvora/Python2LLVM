"""Freeze V169's full approved regression inventory and take fresh paired samples."""
import argparse
import json
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import save
from confirm_v169_r12 import ENVIRONMENT, condition, environment_ok
from measure_v166_relative import read, sha
from measure_v169_relative import paired, plan_cases


def freeze(root, stage, output, cpu):
    prior = root / "target/native-v168/final-stabilization/release-review/release-evidence.json"
    v168 = stage / "v168/elf-audit.json"
    audit_path = stage / "elf-audit/elf-audit.json"
    audit = read(audit_path)
    initial = read(v168)
    baseline = read(root / "dist/pyrustc-native-baseline.json")
    assert baseline["release"] == "V169" and baseline["candidate"] == "r15"
    assert sha(v168) == audit["v168_audit_sha256"]
    assert baseline["compiler_sha256"] == audit["baseline_compiler_sha256"]
    assert baseline["archive_sha256"] == audit["baseline_archive_sha256"]
    assert sha(stage / "pyrustc-native") == audit["candidate_sha256"] == initial["compiler_sha256"]
    assert all(row["identical"] for group in ("older", "v169") for row in audit[group].values())

    cases = plan_cases(read(prior), initial, root)
    preserved = root / "target/native-v170/initial/validated/v168"
    for spec in cases.values():
        binding = spec["elf"]
        # The authenticated copy from the initial review is accessible to a new
        # measurement container. The old archive extraction in /tmp is not.
        path = preserved / Path(binding["candidate"]).relative_to(stage / "v168")
        assert sha(path) == binding["approved_sha256"]
        binding["baseline"] = str(path)
    v169 = root / "target/native-v169/resolution-s16s18/new-r15"
    approved = read(v169 / "protocol.json")
    assert approved["compiler_sha256"] == audit["baseline_compiler_sha256"]
    for name, spec in approved["cases"].items():
        old = v169 / name / "native"
        new = stage / "elf-audit" / name / "native"
        digest = spec["elfs"]["native"]
        assert sha(old) == sha(new) == digest == audit["v169"][name]["approved_sha256"]
        cases[f"v169/{name}"] = {"input": spec["input"], "rss_input": spec["input"], "groups": 1,
                                 "pairs": 15, "floor": 20_000_000, "metric": ["cpu", "rss"],
                                 "whole_group_floor": True,
                                 "elf": {"baseline": str(old), "candidate": str(new),
                                         "approved_sha256": digest, "candidate_sha256": digest}}
    counts = {metric: sum(metric in spec["metric"] for spec in cases.values()) for metric in ("cpu", "rss")}
    assert counts == {"cpu": 115, "rss": 116}
    output.mkdir()
    probe = root / "target/native-v160/stabilized-bench/peak-rss"
    save(output / "protocol.json", {
        "compiler_sha256": audit["candidate_sha256"], "baseline_compiler_sha256": audit["baseline_compiler_sha256"],
        "baseline_archive_sha256": audit["baseline_archive_sha256"], "elf_audit_sha256": sha(audit_path),
        "runner_sha256": sha(Path(__file__)), "prior_v168_plan_sha256": sha(prior),
        "prior_v169_protocol_sha256": sha(v169 / "protocol.json"),
        "probe": str(probe), "probe_sha256": sha(probe), "cpu": cpu, "counts": counts, "cases": cases,
    })
    print("Frozen V169 relative inventory", counts, "and 123 archived ELF comparisons")


def measure(output, shard):
    path = output / "protocol.json"
    protocol = read(path)
    assert protocol["runner_sha256"] == sha(Path(__file__))
    probe = Path(protocol["probe"])
    assert sha(probe) == protocol["probe_sha256"]
    cpu = protocol["cpu"]
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.update(ENVIRONMENT)
    index, count = map(int, shard.split("/"))
    assert 0 <= index < count
    part = output / f"shard-{index}-of-{count}"
    part.mkdir()
    cases = list(protocol["cases"].items())[index::count]
    report = {"protocol_sha256": sha(path), "planned": [name for name, _ in cases], "cases": {}}
    for name, spec in cases:
        dest = part / name
        dest.mkdir(parents=True)
        with tempfile.TemporaryDirectory(dir="/measure") as tmp:
            bindings = dict(spec["elf"])
            for arm, field in (("baseline", "approved_sha256"), ("candidate", "candidate_sha256")):
                staged = Path(tmp) / arm
                shutil.copy2(bindings[arm], staged)
                assert sha(staged) == bindings[field]
                bindings[arm] = str(staged)
            before = condition(cpu)
            result = paired({**spec, "elf": bindings}, dest / "samples.json", probe)
            after = condition(cpu)
            result["before"], result["after"] = before, after
            for metric in spec["metric"]:
                if not environment_ok(before, after, cpu):
                    result[metric]["verdict"] = "MEASUREMENT_UNRESOLVED"
            report["cases"][name] = result
            save(part / "results.json", report)
            print(name, {metric: result[metric] for metric in spec["metric"]}, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("freeze", "measure"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--proof", type=Path)
    parser.add_argument("--cpu", type=int, default=9)
    parser.add_argument("--shard", default="0/1")
    args = parser.parse_args()
    if args.stage == "freeze":
        assert args.proof
        freeze(Path.cwd(), args.proof, args.output, args.cpu)
    else:
        measure(args.output, args.shard)


if __name__ == "__main__":
    main()
