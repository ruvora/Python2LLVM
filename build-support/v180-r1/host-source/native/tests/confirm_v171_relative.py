"""One confirmation of unresolved V170 relative results, A/A followed by A/B."""

import argparse
import json
import math
from pathlib import Path
from statistics import median

from benchmark import save, summarize
from confirm_v169_r12 import condition, environment_ok, phase
from measure_v166_relative import read, sha
from measure_v171_record_fields import preamble, rss_pairs, staged


def freeze(initial, output, cpu, parts=1, part=0):
    source = initial / "relative-inventory.json"
    inventory = read(source)["cases"]
    results = initial / "relative-results.json"
    record = read(results)
    assert sha(source) == record["relative_inventory_sha256"]
    assert set(record["cases"]) == set(inventory), "complete the initial inventory before confirmation"
    plan = {"relative_results_sha256": sha(results), "relative_inventory_sha256": sha(source),
            "cpu": cpu, "pairs_per_phase": 30, "rss_pairs": 30, "aa_floor": 1 / 1.05,
            "floor_ns_per_arm": 1_000_000_000, "target_ns_per_arm": 1_400_000_000,
            "runner_sha256": sha(Path(__file__)), "cases": {}}
    for name, row in record["cases"].items():
        spec = inventory[name]
        identical = spec["elf"]["approved_sha256"] == spec["elf"]["candidate_sha256"]
        def needs_confirmation(metric):
            verdict = row.get(metric, {}).get("verdict", "PASS")
            return verdict == "MEASUREMENT_UNRESOLVED" or (identical and verdict == "PERFORMANCE_FAIL")
        cpu_pending = needs_confirmation("cpu")
        rss_pending = needs_confirmation("rss")
        if not (cpu_pending or rss_pending):
            continue
        item = {**spec, "measure_cpu": cpu_pending, "measure_rss": rss_pending}
        if cpu_pending:
            raw = initial / "relative" / name / "cpu.jsonl"
            assert sha(raw) == row["cpu_sha256"]
            estimate = median(json.loads(line)["net_cpu_ns"]["baseline"] / spec["groups"]
                              for line in raw.read_text().splitlines())
            assert estimate > 0, name
            item["groups"] = max(4, 4 * math.ceil(plan["target_ns_per_arm"] / estimate / 4))
        plan["cases"][name] = item
    probe = read(initial / "protocol.json")
    plan.update(probe=probe["probe"], probe_sha256=probe["probe_sha256"])
    if parts != 1:
        assert 0 <= part < parts
        plan["partition"] = {"parts": parts, "part": part, "assignment": "sorted case index modulo parts"}
        plan["cases"] = {name: plan["cases"][name] for index, name in enumerate(sorted(plan["cases"]))
                         if index % parts == part}
    output.mkdir(parents=True, exist_ok=False)
    save(output / "protocol.json", plan)
    print(f"{len(plan['cases'])} unresolved cases have a frozen confirmation")


def measure(output):
    path = output / "protocol.json"
    plan = read(path)
    assert plan["runner_sha256"] == sha(Path(__file__))
    cpu = plan["cpu"]
    preamble(cpu)
    probe = Path(plan["probe"])
    assert sha(probe) == plan["probe_sha256"]
    result_path = output / "results.json"
    report = read(result_path) if result_path.exists() else {"protocol_sha256": sha(path), "cases": {}}
    assert report["protocol_sha256"] == sha(path)
    for name, spec in plan["cases"].items():
        if name in report["cases"]:
            continue
        dest = output / name
        dest.mkdir(parents=True)
        binding = spec["elf"]
        with staged({"baseline": (Path(binding["baseline"]), binding["approved_sha256"]),
                     "candidate": (Path(binding["candidate"]), binding["candidate_sha256"])}) as paths:
            aa_arms = dict.fromkeys(paths, paths["baseline"])
            row = {}
            if spec["measure_cpu"]:
                aa = phase(aa_arms, spec, plan, dest / "cpu-aa.jsonl", "aa")
                row["cpu_aa"] = aa
                if aa["cpu"]["candidate"]["verdict"] == "PASS":
                    row["cpu_ab"] = phase(paths, spec, plan, dest / "cpu-ab.jsonl", "ab")
            if spec["measure_rss"]:
                before = condition(cpu)
                rs = rss_pairs(aa_arms, probe, spec["rss_input"], plan["rss_pairs"])
                save(dest / "rss-aa.json", rs)
                aa = summarize([p["candidate"]["peak_rss_kib"] / p["baseline"]["peak_rss_kib"] for p in rs], 1.10, False)
                after = condition(cpu)
                if aa["ci95"][0] < 1 / 1.10 or not environment_ok(before, after, cpu):
                    aa["verdict"] = "MEASUREMENT_UNRESOLVED"
                row["rss_aa"] = {"interval": aa, "sha256": sha(dest / "rss-aa.json"),
                                 "before": before, "after": after}
                if aa["verdict"] == "PASS":
                    rs = rss_pairs(paths, probe, spec["rss_input"], plan["rss_pairs"])
                    save(dest / "rss-ab.json", rs)
                    ab = summarize([p["candidate"]["peak_rss_kib"] / p["baseline"]["peak_rss_kib"] for p in rs], 1.10, False)
                    row["rss_ab"] = {"interval": ab, "sha256": sha(dest / "rss-ab.json")}
        report["cases"][name] = row
        save(result_path, report)
        print(name, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("freeze", "measure"))
    parser.add_argument("initial", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=4)
    parser.add_argument("--parts", type=int, default=1)
    parser.add_argument("--part", type=int, default=0)
    args = parser.parse_args()
    if args.action == "freeze":
        freeze(args.initial, args.output, args.cpu, args.parts, args.part)
    else:
        measure(args.output)


if __name__ == "__main__":
    main()
