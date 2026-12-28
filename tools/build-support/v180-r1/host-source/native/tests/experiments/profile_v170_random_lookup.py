"""Relink the original r4 random-lookup object for a non-release comparison."""
import argparse
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from benchmark import run, save, summarize
from confirm_v169_r12 import condition, environment_ok
from measure_v166_relative import sha

CASES = ("str-random", "str-sequential")
VARIANTS = ("direct_parts", "row_only", "short_first")


def build(suite, output):
    output.mkdir()
    protocol = {"suite_sha256": sha(suite / "built.json"), "variants": {}, "cases": {}}
    original = json.loads((suite / "built.json").read_bytes())
    backend = HERE.parents[1] / "src/backend"
    support = backend / "strdict_support.c"
    fix = "int64_t pyr_native_strdict_find_parts("
    assert support.read_text().count(fix) == 1
    variant_source = output / "strrecord_experiment.c"
    variant_source.write_text(support.read_text().replace(fix, "int64_t pyr_v170_original_find_parts(")
                              + '\n#include "v170_lookup_variants.inc"\n')
    flags = ["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC", "-ffunction-sections",
             "-DPYR_STRDICT_RECORD_VALUES", "-DPYR_STRDICT_NO_STATIC_HASH",
             "-I", backend, "-I", HERE]
    for code, variant in enumerate(VARIANTS, 1):
        path = output / f"{variant}.o"
        subprocess.run([*flags, f"-DPYR_V170_STUDY_RELINK={code}", "-c", variant_source, "-o", path], check=True)
        protocol["variants"][variant] = sha(path)
    for name in CASES:
        reference = original["cases"][name]
        folder = output / name
        folder.mkdir()
        source = suite / name
        cases = {"input": reference["input"], "arms": {}, "native_object_sha256": sha(source / "native.o")}
        for arm in ("native", "practical"):
            shutil.copyfile(source / arm, folder / arm)
            (folder / arm).chmod(0o755)
            assert sha(folder / arm) == reference["elfs"][arm]
            cases["arms"][arm] = reference["elfs"][arm]
        objects = sorted(file for file in source.glob("native.*.o") if file.name != "native.strrecord_dict.o")
        for variant in VARIANTS:
            target = folder / variant
            subprocess.run(["cc", "-pie", "-Wl,--gc-sections", source / "native.o", *objects,
                            output / f"{variant}.o", "-o", target], check=True)
            cases["arms"][variant] = sha(target)
        for value in (0, 37, reference["input"]):
            actual = [run([folder / arm], value) for arm in cases["arms"]]
            assert all(x["status"] == 0 for x in actual) and len({x["output"] for x in actual}) == 1
        protocol["cases"][name] = cases
    subprocess.run([*flags, HERE / "profile_v170_random_lookup.c", "-o", output / "profile"], check=True)
    protocol["profile_sha256"] = sha(output / "profile")
    protocol["runtime_sha256"] = sha(support)
    protocol["variants_include_sha256"] = sha(HERE / "v170_lookup_variants.inc")
    protocol["pairs"] = 15
    save(output / "protocol.json", protocol)


def measure(output, cpu):
    os.sched_setaffinity(0, {cpu})
    before = condition(cpu)
    assert before["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    protocol_file = output / "protocol.json"
    protocol = json.loads(protocol_file.read_bytes())
    assert sha(output / "profile") == protocol["profile_sha256"]
    with tempfile.TemporaryDirectory(dir="/measure") as dest:
        staged = Path(dest) / "profile"
        shutil.copy2(output / "profile", staged)
        completed = subprocess.run([staged], check=True, text=True, capture_output=True)
    (output / "phase-samples.txt").write_text(completed.stdout)
    phases = {}
    for line in completed.stdout.splitlines():
        _, name, time, _ = line.split()
        phases.setdefault(name, []).append(int(time))
    report = {"protocol_sha256": sha(protocol_file), "before": before,
              "phase_median_ns": {name: median(times) for name, times in phases.items()}, "cases": {}}
    for name, spec in protocol["cases"].items():
        trials = []
        with tempfile.TemporaryDirectory(dir="/measure") as dest:
            paths = {}
            for arm, digest in spec["arms"].items():
                path = Path(dest) / arm
                shutil.copy2(output / name / arm, path)
                assert sha(path) == digest
                paths[arm] = path
            arms = tuple(paths)
            n = spec["input"]
            for pair in range(protocol["pairs"]):
                offset = pair % len(arms)
                order = arms[offset:] + arms[:offset]
                if pair % 2:
                    order = order[::-1]
                inputs = (0, n) if pair % 2 == 0 else (n, 0)
                row = {arm: {value: run([paths[arm]], value) for value in inputs} for arm in order}
                for value in inputs:
                    assert all(record[value]["status"] == 0 for record in row.values())
                    assert len({record[value]["output"] for record in row.values()}) == 1
                trials.append({"order": order, "inputs": inputs, "runs": row})
        raw = output / name / "samples.json"
        save(raw, trials)
        nets = [{arm: trial["runs"][arm][n]["cpu_ns"] - trial["runs"][arm][0]["cpu_ns"]
                 for arm in spec["arms"]} for trial in trials]
        assert all(value > 0 for row in nets for value in row.values())
        report["cases"][name] = {
            "raw_sha256": sha(raw),
            "median_cpu_ns": {arm: median(row[arm] for row in nets) for arm in spec["arms"]},
            "native_time_ratio": {arm: summarize([row[arm] / row["native"] for row in nets], 1, False)
                                  for arm in VARIANTS},
            "practical_efficiency": {arm: summarize([row["practical"] / row[arm] for row in nets], .90, True)
                                     for arm in ("native", *VARIANTS)},
        }
    report["after"] = condition(cpu)
    assert environment_ok(before, report["after"], cpu)
    report["classification"] = "independent stage and relink study; not a release measurement"
    save(output / "results.json", report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("build", "measure"))
    parser.add_argument("directory", type=Path)
    parser.add_argument("--suite", type=Path)
    parser.add_argument("--cpu", type=int)
    args = parser.parse_args()
    if args.command == "build":
        assert args.suite
        build(args.suite, args.directory)
    else:
        assert args.cpu is not None
        measure(args.directory, args.cpu)


if __name__ == "__main__":
    main()
