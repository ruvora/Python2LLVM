"""Bind V171 benchmark ELFs and reproduce exploratory or confirmatory statistics."""

import argparse
from contextlib import contextmanager
import itertools
import json
import math
import os
from pathlib import Path
import shutil
from statistics import median
import tempfile

from benchmark import rss_probe, run, save, summarize
from confirm_v169_r12 import ENVIRONMENT, condition, environment_ok
from measure_v166_relative import read, sha
from regress_v164 import retain_output_hash

ARMS = ("native", "practical", "same_c_storage")
CONTROLS = ARMS[1:]


def relative_inventory(root, phase, audit):
    prior = root / "target/native-v170/stabilization/r5/final-new-cpu-review-verified/relative/protocol.json"
    baseline = read(prior)
    by_hash = {value["approved_sha256"]: value for value in audit["cases"].values()}
    evidence = root / "target/native-v170/stabilization/r6/pyrustc-v170-r6-final-measured-review/release-evidence.json"
    decision = read(evidence)
    official = read(root / "dist/pyrustc-native-baseline.json")
    assert decision["compiler_sha256"] == official["compiler_sha256"]
    assert baseline["counts"] == {"cpu": 115, "rss": 116}
    cases = {}
    for name, prior_case in baseline["cases"].items():
        old = prior_case["elf"]["baseline"]
        digest = prior_case["elf"]["approved_sha256"]
        assert sha(Path(old)) == digest
        row = by_hash[digest]
        cases[name] = {**prior_case, "elf": {"baseline": old, **row}}
        if "cpu" in prior_case["metric"]:
            assert decision["gates"]["relative_cpu_individual"][name] == "PASS"
    approved_build = root / "target/native-v170/stabilization/r6/pyrustc-v170-r6-final-measured-review/suite/built.json"
    built = read(approved_build)
    assert built["compiler_sha256"] == decision["compiler_sha256"]
    for name, spec in built["cases"].items():
        old = approved_build.parent / name / "native"
        row = audit["cases"][f"v170/{name}"]
        assert spec["elfs"]["native"] == sha(old) == row["approved_sha256"]
        cases[f"v170/{name}"] = {"input": spec["input"], "rss_input": spec["input"],
                               "groups": 1, "pairs": 15, "floor": 20_000_000,
                               "metric": ["cpu", "rss"], "whole_group_floor": True,
                               "elf": {"baseline": str(old), **row}}
    assert {metric: sum(metric in row["metric"] for row in cases.values())
            for metric in ("cpu", "rss")} == {"cpu": 143, "rss": 144}
    return {"protocol_sha256": sha(prior), "approved_measurements_sha256": sha(evidence),
            "audit_sha256": sha(phase / "audit/audit.json"), "cases": cases}


@contextmanager
def staged(bindings):
    with tempfile.TemporaryDirectory(dir="/measure") as scratch:
        arms = {}
        for name, (source, digest) in bindings.items():
            path = Path(scratch) / name
            shutil.copyfile(source, path)
            path.chmod(0o555)
            assert sha(path) == digest
            arms[name] = path
        yield arms
        assert all(sha(path) == bindings[name][1] for name, path in arms.items())


def preamble(cpu):
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max"
    os.environ.update(ENVIRONMENT)
    assert Path("/measure").is_mount()


def freeze(root, phase, output, cpu, mode):
    preamble(cpu)
    output.mkdir(parents=True, exist_ok=False)
    built = read(phase / "bench/built.json")
    audit = read(phase / "audit/audit.json")
    assert sha(phase / "pyrustc-native-v171-phase6") == built["compiler_sha256"] == audit["compiler_sha256"]
    probe = root / "target/native-v160/stabilized-bench/peak-rss"
    plan = {"classification": mode, "cpu": cpu, "compiler_sha256": built["compiler_sha256"],
            "build_sha256": sha(phase / "bench/built.json"), "runner_sha256": sha(Path(__file__)),
            "probe": str(probe), "probe_sha256": sha(probe), "pairs_per_phase": 5 if mode == "exploratory" else 30,
            "rss_pairs": 15 if mode == "confirmatory" else 5,
            "floor_ns_per_arm": 100_000_000 if mode == "confirmatory" else 0,
            "before": condition(cpu), "cases": {}}
    for case, row in built["cases"].items():
        spec = {"input": row["input"], "elfs": row["elfs"], "groups": 1}
        if mode == "confirmatory":
            with staged({arm: (phase / "bench" / case / arm, digest)
                         for arm, digest in spec["elfs"].items()}) as arms:
                rows = [{arm: {count: run([path], count, split_cpu=True)
                               for count in (0, spec["input"])} for arm, path in arms.items()}
                        for _ in range(3)]
                costs = {arm: median(trial[arm][spec["input"]]["cpu_ns"] - trial[arm][0]["cpu_ns"]
                                     for trial in rows) for arm in arms}
                fastest, slowest = min(costs.values()), max(costs.values())
                # Bound a confirmation pair by a predeclared duration budget.
                # The reporting floor still applies if a very fast arm cannot
                # reach it within this budget.
                wanted = math.ceil(180_000_000 / max(fastest, 1))
                budget = max(1, 1_000_000_000 // max(slowest, 1))
                spec.update(calibration=rows, groups=min(wanted, budget))
        plan["cases"][case] = spec
    save(output / "protocol.json", plan)
    save(output / "relative-inventory.json", relative_inventory(root, phase, audit))


def rss_pairs(arms, probe, n, count):
    orders = list(itertools.permutations(arms))
    samples = []
    for index in range(count):
        row = {arm: retain_output_hash(rss_probe(probe, [arms[arm]], n, timeout=120))
               for arm in orders[index % len(orders)]}
        assert len({record["output_sha256"] for record in row.values()}) == 1
        samples.append(row)
    return samples


def summarize_new(cpu, samples, protocol, spec, before, after):
    minimum = min(min(row.values()) for row in cpu)
    eligible = minimum > 0 and minimum >= spec.get("floor_ns_per_arm", protocol["floor_ns_per_arm"])
    valid_environment = environment_ok(before, after, protocol["cpu"])
    result = {"minimum_net_ns": minimum, "environment_ok": valid_environment, "cpu": {}, "rss": {}}
    for arm in CONTROLS:
        if min(cpu_sample["native"] for cpu_sample in cpu) > 0:
            interval = summarize([row[arm] / row["native"] for row in cpu], .90, True)
        else:
            interval = {"verdict": "MEASUREMENT_UNRESOLVED"}
        if not eligible or not valid_environment:
            interval["verdict"] = "MEASUREMENT_UNRESOLVED"
        result["cpu"][arm] = interval
        result["rss"][arm] = summarize([row["native"]["peak_rss_kib"] / row[arm]["peak_rss_kib"]
                                         for row in samples], 1.20, False)
    result["median_net_cpu_ns"] = {arm: median(row[arm] for row in cpu) for arm in ARMS}
    return result


def new_cpu(arms, spec, protocol, path):
    n, groups = spec["input"], spec["groups"]
    orders = [(order, counts) for order in itertools.permutations(arms) for counts in ((0, n), (n, 0))]
    expected = {}
    totals = []
    with path.open("x", encoding="utf-8") as stream:
        for index in range(protocol["pairs_per_phase"]):
            pair = {arm: 0 for arm in arms}
            entries = []
            for group in range(groups):
                order, counts = orders[(index * groups + group) % len(orders)]
                for arm in order:
                    measured = {}
                    for count in counts:
                        row = retain_output_hash(run([arms[arm]], count, split_cpu=True))
                        assert row["status"] == 0
                        assert expected.setdefault(count, row["output_sha256"]) == row["output_sha256"]
                        measured[count] = row["cpu_ns"]
                        entries.append({"arm": arm, "input": count, **row})
                    pair[arm] += measured[n] - measured[0]
            stream.write(json.dumps({"pair": index, "net_cpu_ns": pair, "runs": entries}) + "\n")
            stream.flush()
            totals.append(pair)
    return totals


def measure(phase, output, selected):
    plan = read(output / "protocol.json")
    assert sha(Path(__file__)) == plan["runner_sha256"]
    assert sha(phase / "pyrustc-native-v171-phase6") == plan["compiler_sha256"]
    preamble(plan["cpu"])
    probe = Path(plan["probe"])
    assert sha(probe) == plan["probe_sha256"]
    path = output / "results.json"
    report = read(path) if path.exists() else {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    assert report["protocol_sha256"] == sha(output / "protocol.json")
    for case in selected or plan["cases"]:
        assert case not in report["cases"], "a confirmed sample may not be overwritten"
        spec = plan["cases"][case]
        folder = output / case
        folder.mkdir()
        with staged({arm: (phase / "bench" / case / arm, digest) for arm, digest in spec["elfs"].items()}) as arms:
            before = condition(plan["cpu"])
            cpu = new_cpu(arms, spec, plan, folder / "cpu.jsonl")
            samples = rss_pairs(arms, probe, spec["input"], plan["rss_pairs"])
            after = condition(plan["cpu"])
        save(folder / "rss.json", samples)
        row = summarize_new(cpu, samples, plan, spec, before, after)
        row.update(before=before, after=after, cpu_sha256=sha(folder / "cpu.jsonl"),
                   rss_sha256=sha(folder / "rss.json"))
        report["cases"][case] = row
        save(path, report)
        print(case, "CPU", row["cpu"], "RSS", row["rss"], flush=True)


def verify(output):
    plan = read(output / "protocol.json")
    report = read(output / "results.json")
    assert report["protocol_sha256"] == sha(output / "protocol.json")
    for case, row in report["cases"].items():
        spec = plan["cases"][case]
        cpu_path, rss_path = output / case / "cpu.jsonl", output / case / "rss.json"
        assert sha(cpu_path) == row["cpu_sha256"] and sha(rss_path) == row["rss_sha256"]
        totals = []
        hashes = {}
        for index, line in enumerate(cpu_path.read_text().splitlines()):
            sample = json.loads(line)
            assert sample["pair"] == index and len(sample["runs"]) == 2 * spec["groups"] * len(ARMS)
            pair = dict.fromkeys(ARMS, 0)
            for trial in sample["runs"]:
                assert trial["status"] == 0 and abs(trial["user_ns"] + trial["system_ns"] - trial["cpu_ns"]) <= 1
                assert hashes.setdefault(trial["input"], trial["output_sha256"]) == trial["output_sha256"]
                pair[trial["arm"]] += trial["cpu_ns"] * (1 if trial["input"] == spec["input"] else -1)
            assert pair == sample["net_cpu_ns"]
            totals.append(pair)
        rss = read(rss_path)
        assert len(totals) == plan["pairs_per_phase"] and len(rss) == plan["rss_pairs"]
        assert all(item["output_sha256"] == hashes[spec["input"]] for sample in rss for item in sample.values())
        clean = summarize_new(totals, rss, plan, spec, row["before"], row["after"])
        assert all(row[key] == value for key, value in clean.items()), case
    print(f"{len(report['cases'])}/{len(plan['cases'])} cases replayed from CPU/RSS samples ({plan['classification']})")


def relative_measure(output, selected, cpu):
    base = read(output / "protocol.json")
    preamble(cpu)
    probe = Path(base["probe"])
    assert sha(probe) == base["probe_sha256"]
    inventory = output / "relative-inventory.json"
    cases = read(inventory)["cases"]
    result_path = output / "relative-results.json"
    report = read(result_path) if result_path.exists() else {
        "relative_inventory_sha256": sha(inventory), "cpu": cpu, "cases": {}}
    assert report["relative_inventory_sha256"] == sha(inventory) and report["cpu"] == cpu
    for case in selected or cases:
        if case in report["cases"]:
            continue
        spec = cases[case]
        evidence = output / "relative" / case
        evidence.mkdir(parents=True, exist_ok=False)
        binding = spec["elf"]
        with staged({"baseline": (Path(binding["baseline"]), binding["approved_sha256"]),
                     "candidate": (Path(binding["candidate"]), binding["candidate_sha256"])}) as arms:
            before = condition(cpu)
            if "cpu" in spec["metric"]:
                new_cpu(arms, spec, {"pairs_per_phase": spec["pairs"]}, evidence / "cpu.jsonl")
            if "rss" in spec["metric"]:
                save(evidence / "rss.json", rss_pairs(arms, probe, spec["rss_input"], 15))
            after = condition(cpu)
        row = {"before": before, "after": after}
        row.update(relative_statistics(spec, row, cpu, evidence))
        report["cases"][case] = row
        save(result_path, report)
        print(case, row.get("cpu"), row.get("rss"), flush=True)


def relative_statistics(spec, row, cpu, evidence):
    stats = {}
    if "cpu" in spec["metric"]:
        arms = ("baseline", "candidate")
        minimum = None
        ratios = []
        path = evidence / "cpu.jsonl"
        for index, line in enumerate(path.read_text().splitlines()):
            raw = json.loads(line)
            assert raw["pair"] == index
            assert len(raw["runs"]) == 4 * spec["groups"]
            values = dict.fromkeys(arms, 0)
            for offset in range(0, len(raw["runs"]), 2):
                first, second = raw["runs"][offset:offset + 2]
                assert first["arm"] == second["arm"] and first["status"] == second["status"] == 0
                full, empty = (second, first) if first["input"] == 0 else (first, second)
                assert (full["input"], empty["input"]) == (spec["input"], 0)
                value = full["cpu_ns"] - empty["cpu_ns"]
                if not spec["whole_group_floor"]:
                    minimum = value if minimum is None else min(minimum, value)
                values[first["arm"]] += value
            assert values == raw["net_cpu_ns"]
            if spec["whole_group_floor"]:
                least = min(values.values())
                minimum = least if minimum is None else min(minimum, least)
            if values["baseline"] > 0 and values["candidate"] > 0:
                ratios.append(values["candidate"] / values["baseline"])
        result = summarize(ratios, 1.05, False) if len(ratios) == spec["pairs"] else {}
        if (not environment_ok(row["before"], row["after"], cpu) or minimum < spec["floor"]
                or len(ratios) != spec["pairs"]):
            result["verdict"] = "MEASUREMENT_UNRESOLVED"
        stats.update(cpu=result, cpu_sha256=sha(path), minimum_net_ns=minimum)
    if "rss" in spec["metric"]:
        path = evidence / "rss.json"
        rows = read(path)
        assert len(rows) == 15 and all(r["baseline"]["output_sha256"] == r["candidate"]["output_sha256"] for r in rows)
        result = summarize([r["candidate"]["peak_rss_kib"] / r["baseline"]["peak_rss_kib"] for r in rows], 1.10, False)
        stats.update(rss=result, rss_sha256=sha(path))
    return stats


def verify_relative(output):
    inventory = output / "relative-inventory.json"
    cases = read(inventory)["cases"]
    report = read(output / "relative-results.json")
    assert report["relative_inventory_sha256"] == sha(inventory)
    cpu = report["cpu"]
    for case, row in report["cases"].items():
        calculated = relative_statistics(cases[case], row, cpu, output / "relative" / case)
        assert all(row[key] == value for key, value in calculated.items()), case
    print(f"{len(report['cases'])}/{len(cases)} relative cases replayed from CPU/RSS samples")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("freeze", "measure", "verify", "relative", "verify-relative"))
    parser.add_argument("phase", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=7)
    parser.add_argument("--mode", choices=("exploratory", "confirmatory"), default="exploratory")
    parser.add_argument("--case", action="append")
    args = parser.parse_args()
    if args.action == "freeze":
        freeze(Path(__file__).resolve().parents[2], args.phase, args.output, args.cpu, args.mode)
    elif args.action == "measure":
        measure(args.phase, args.output, args.case)
    elif args.action == "relative":
        relative_measure(args.output, args.case, args.cpu)
    elif args.action == "verify-relative":
        verify_relative(args.output)
    else:
        verify(args.output)


if __name__ == "__main__":
    main()
