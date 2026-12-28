"""V168 regression: archived workloads, raw paired CPU/RSS, and A/A fallback."""
import argparse
import os
from pathlib import Path
from statistics import median

from benchmark import rss_probe, run, save, summarize
from measure_v166_relative import read, sha
from measure_v167_resolution import condition, measure
from regress_v164 import retain_output_hash


def plan_cases(evidence, audit, workspace):
    final = workspace / "target/native-v168/final-stabilization"
    rss = read(final / "v167-rss/results.json")["cases"]
    scalars = read(workspace / "target/native-v163/stabilization/baseline/gate.json")["cases"]
    cases = {}

    def binding(key):
        result = dict(audit["cases"][key])
        baseline = Path(result["baseline"])
        if not baseline.exists():
            # A worker can use the byte-identical original workspace artifact
            # if it has no mount for the archive extracted by the audit worker.
            _, suffix = str(baseline).split("/evidence/", 1)
            original = (workspace / suffix).resolve()
            assert original.is_relative_to(workspace) and sha(original) == result["approved_sha256"]
            result["baseline"] = str(original)
        return result

    for name, row in evidence["v167_relative"].items():
        key = "approved/independent" if name == "independent-final/long-lookups" else f"regression/{name}"
        bind = binding(key)
        data = rss.get(name)
        if data:
            count, rss_n, floor = (data[k] for k in ("input", "rss_input", "invocation_floor_ns"))
        else:
            count = rss_n = scalars[name.removeprefix("v165/scalar-")]["iterations"]
            floor = 50_000_000
        groups = data["repeats"] if name == "independent-final/long-lookups" else 1
        pairs = 15
        if name == "v165/dict-insert":
            insert = read(final / "insert-relative/results.json")["cases"][name]
            pairs = len(insert["ab"]["pairs"])
            groups = len(insert["ab"]["pairs"][0]["runs"]) // 4
        cases[name] = {"input": count, "rss_input": rss_n, "groups": groups, "pairs": pairs,
                       "floor": floor, "metric": [x for x in ("cpu", "rss") if x in row], "elf": bind,
                       "whole_group_floor": name == "v165/dict-insert"}
    for name, row in evidence["new"].items():
        source = Path(row["source"])
        suite = source.parent.name
        data = read(source)["cases"][name]
        bind = binding("approved/compaction" if name == "compaction" else f"measured/{suite}/{name}")
        if name == "compaction":
            previous = row["indexmap"]["reused_approval"]
            data = read(Path(previous["raw_results"]))["cases"][name]
            assert bind["approved_sha256"] == previous["prior_native_sha256"]
        count = data.get("count", data.get("input"))
        cases[f"v168/{name}"] = {"input": count, "rss_input": count, "groups": data.get("groups", 1),
                                 "pairs": 15, "floor": 20_000_000, "metric": ["cpu", "rss"], "elf": bind,
                                 "whole_group_floor": True}
    return cases


def paired(spec, output, probe):
    paths = {arm: spec["elf"][arm] for arm in ("baseline", "candidate")}
    assert sha(Path(paths["baseline"])) == spec["elf"]["approved_sha256"]
    assert sha(Path(paths["candidate"])) == spec["elf"]["candidate_sha256"]
    cpu, peaks = [], []
    for index in range(spec["pairs"]):
        pair = []
        for group in range(spec["groups"] if "cpu" in spec["metric"] else 0):
            arms = tuple(paths) if (index + group) % 2 == 0 else tuple(reversed(paths))
            inputs = (0, spec["input"]) if (index + group) % 2 == 0 else (spec["input"], 0)
            runs = {arm: {n: retain_output_hash(run([paths[arm]], n, split_cpu=True)) for n in inputs} for arm in arms}
            for n in inputs:
                assert len({(data[n]["status"], data[n]["output_sha256"]) for data in runs.values()}) == 1
                assert runs["baseline"][n]["status"] == 0
            pair.append(runs)
        cpu.append(pair)
        if "rss" in spec["metric"] and index < 15:
            peaks.append({arm: retain_output_hash(rss_probe(probe, [paths[arm]], spec["rss_input"], timeout=120))
                          for arm in (tuple(paths) if index % 2 == 0 else tuple(reversed(paths)))})
            assert peaks[-1]["baseline"]["output_sha256"] == peaks[-1]["candidate"]["output_sha256"]
    save(output, {"cpu": cpu, "rss": peaks})
    row = {"samples_sha256": sha(output)}
    if "cpu" in spec["metric"]:
        net = [{arm: [group[arm][spec["input"]]["cpu_ns"] - group[arm][0]["cpu_ns"] for group in pair]
                for arm in paths} for pair in cpu]
        floor = min(sum(values) if spec["whole_group_floor"] else min(values) for row in net for values in row.values())
        ci = summarize([sum(row["candidate"]) / sum(row["baseline"]) for row in net], 1.05, False)
        if floor < spec["floor"]:
            ci["verdict"] = "MEASUREMENT_UNRESOLVED"
        row.update(cpu=ci, minimum_ns=floor,
                   baseline_invocation_median_ns=median(n for part in net for n in part["baseline"]))
    if "rss" in spec["metric"]:
        row["rss"] = summarize([x["candidate"]["peak_rss_kib"] / x["baseline"]["peak_rss_kib"] for x in peaks], 1.10, False)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("measure", "resolution"))
    parser.add_argument("audit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=3)
    parser.add_argument("--prior", type=Path)
    parser.add_argument("--completed", type=Path, help="retain already completed initial paired cases")
    parser.add_argument("--shard", default="0/1", help="zero-based deterministic shard I/N")
    parser.add_argument("--case", action="append", help="run the named outstanding case only")
    args = parser.parse_args()
    workspace = Path.cwd()
    release = workspace / "target/native-v168/final-stabilization/release-review/release-evidence.json"
    probe = workspace / "target/native-v168/pilot-static-cache/peak-rss"
    args.output.mkdir(parents=True, exist_ok=False)
    os.sched_setaffinity(0, {args.cpu})
    os.environ.update(LC_ALL="C", TZ="UTC", PATH="/usr/bin:/bin")
    audit = read(args.audit)
    protocol = {"audit_sha256": sha(args.audit), "compiler_sha256": audit["compiler_sha256"],
                "prior_evidence_sha256": sha(release), "probe_sha256": sha(probe), "cpu": args.cpu,
                "cases": plan_cases(read(release), audit, workspace)}
    if args.phase == "resolution":
        previous = read(args.prior)
        protocol["cases"] = {name: {**spec, "calibration_groups": int(max(spec["groups"], 2, 2 * ((150_000_000 + timing - 1) // timing)))}
                             for name, spec in protocol["cases"].items()
                             if name in previous["cases"]
                             and previous["cases"][name].get("cpu", {}).get("verdict", "PASS") != "PASS"
                             and (timing := previous["cases"][name]["baseline_invocation_median_ns"]) > 0}
        protocol["initial_results_sha256"] = sha(args.prior)
        protocol["calibration_net_cpu_floor_ns_per_group"] = 150_000_000
    if args.completed:
        completed = read(args.completed)["cases"]
        protocol["cases"] = {name: spec for name, spec in protocol["cases"].items() if name not in completed}
        protocol["completed_sha256"] = sha(args.completed)
    if args.case:
        assert set(args.case) <= set(protocol["cases"])
        protocol["cases"] = {name: spec for name, spec in protocol["cases"].items() if name in args.case}
    shard, total = map(int, args.shard.split("/"))
    assert 0 <= shard < total
    protocol["shard"] = args.shard
    protocol["cases"] = {name: spec for index, (name, spec) in enumerate(protocol["cases"].items())
                         if index % total == shard}
    save(args.output / "protocol.json", protocol)
    results = {"protocol_sha256": sha(args.output / "protocol.json"), "before": condition(), "cases": {}}
    for name, spec in protocol["cases"].items():
        output = args.output / name
        output.mkdir(parents=True)
        if args.phase == "resolution":
            paths = {key: Path(spec["elf"][key]) for key in ("baseline", "candidate")}
            groups = spec["calibration_groups"]
            # The calibration unit is a group of independent invocations of
            # the existing executable. The helper requires 150 ms per arm.
            floor = 0
            aa = measure(paths["baseline"], paths["baseline"], spec["input"], groups, floor, "aa")
            save(output / "aa.json", aa)
            if aa["cpu"]["verdict"] == "PASS":
                ab = measure(paths["baseline"], paths["candidate"], spec["input"], groups, floor, "ab")
                save(output / "ab.json", ab)
                row = {"cpu": ab["cpu"], "aa": aa["cpu"], "samples_sha256": sha(output / "ab.json")}
            else:
                row = {"cpu": {"verdict": "MEASUREMENT_UNRESOLVED"}, "aa": aa["cpu"]}
        else:
            row = paired(spec, output / "samples.json", probe)
        results["cases"][name] = row
        save(args.output / "results.json", results)
        print(name, row.get("cpu"), row.get("rss"), flush=True)
    results["after"] = condition()
    save(args.output / "results.json", results)


if __name__ == "__main__":
    main()
