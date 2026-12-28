"""Recalibrate and recheck only the two V168 V167-relative CPU gates."""

import argparse
import os
from pathlib import Path

from benchmark import save
from measure_v166_relative import read, sha
from measure_v167_resolution import ENVIRONMENT, PAIRS, condition, measure
from measure_v168_relative import cases


NAMES = ("v165/dict-insert", "v165/dict-large")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("candidate", type=Path, help="Directory with compiler and elf-audit")
    parser.add_argument("output", type=Path)
    parser.add_argument("--insert-recalibration", type=Path,
                        help="The earlier A/A plan whose only remaining case is dict-insert")
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {3}
    os.environ.update(LC_ALL="C", TZ="UTC")
    output = args.output.resolve()
    output.mkdir(parents=True)
    prior_file = args.previous / "relative-confirmation/protocol.json"
    prior = read(prior_file)["steps"]
    steps = {
        name: {"input": prior[name]["input"], "groups": 2 * prior[name]["groups"],
               "floor_ns": prior[name]["floor"], "elf_sha256": prior[name]["after"]}
        for name in NAMES
    }
    pairs = PAIRS
    environment = {"LC_ALL": "C", "TZ": "UTC"}
    if args.insert_recalibration:
        prior_file = args.insert_recalibration
        earlier = read(prior_file)
        name = NAMES[0]
        step = earlier["steps"][name]
        steps = {name: {**step, "groups": step["groups"] + step["groups"] // 2}}
        pairs = 2 * earlier["pairs"]
        environment = ENVIRONMENT
        os.environ.clear()
        os.environ.update(environment)
    protocol = {"pairs": pairs, "cpu": 3, "steps": steps, "environment": environment,
                "previous_protocol_sha256": sha(prior_file),
                "compiler_sha256": sha(args.candidate / "pyrustc-native")}
    save(output / "protocol.json", protocol)
    report = {"before": condition(), "protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for name, old, new, *_ in cases(args.candidate / "elf-audit", output):
        if name not in steps:
            continue
        step = steps[name]
        assert sha(old) == sha(new) == step["elf_sha256"], name
        spec = (step["input"], step["groups"], step["floor_ns"])
        aa = measure(old, old, *spec, "aa", pair_count=pairs)
        row = {"aa": aa, "cpu": {"verdict": "MEASUREMENT_UNRESOLVED"}}
        report["cases"][name] = row
        save(output / "results.json", report)
        if aa["cpu"]["verdict"] == "PASS":
            row["ab"] = measure(old, new, *spec, "ab", pair_count=pairs)
            row["cpu"] = row["ab"]["cpu"]
        report["cases"][name] = row
        save(output / "results.json", report)
        print(name, aa["cpu"], row["cpu"], flush=True)
        if len(report["cases"]) == len(steps):
            break
    assert set(report["cases"]) == set(steps)
    report["after"] = condition()
    save(output / "results.json", report)


if __name__ == "__main__":
    main()
