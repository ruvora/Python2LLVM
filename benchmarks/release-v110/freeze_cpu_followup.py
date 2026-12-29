"""Lock independent CPU batches while preserving each inventory reset and its workload."""

from argparse import ArgumentParser
from datetime import datetime, timezone
from pathlib import Path

from harness import digest, dump, load


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--eligibility", type=Path)
    args = parser.parse_args()
    plan = load(args.previous)
    candidate = load(args.candidate) if args.candidate else None
    if candidate:
        for app, asset in (("APP01", "a7a"), ("APP06", "stock-4096")):
            plan["suites"][app]["binary_sha256"]["native"] = candidate["binaries"][asset]["sha256"]
    selected = ("APP01", "APP06", "A8-A_after_fix", "A8-B_after_fix")
    plan["suites"] = {name: plan["suites"][name] for name in selected}
    plan["diagnostics"] = {name: plan["diagnostics"][name]
                           for name in ("APP01_same_v180", "APP06_same_v180")}
    for name in ("APP01", "APP06"):
        spec = plan["suites"][name]
        assert spec["cpu_affinity"] == [4, 6]
        spec["fresh_processes_per_arm"] *= 4
        spec["minimum_cpu_ns_per_arm"] *= 4
        assert len(plan["orders"][spec["order"]]) == 30
        assert len(plan["orders"][plan["diagnostics"][f"{name}_same_v180"]["order"]]) == 8
    plan.pop("scoped_prerequisites", None)
    plan.update(
        id="v1.1.0-r1-workload-cpu-followup",
        frozen_utc=datetime.now(timezone.utc).isoformat(),
        previous_lock_sha256=digest(args.previous),
        candidate_source=candidate["source_revision"] if candidate else None,
        candidate_receipt_sha256=digest(args.candidate) if candidate else None,
        reset_policy="Four times as many independent resets on both arms. Retain each reset's request mix and stock.",
    )
    if candidate:
        if not args.eligibility:
            parser.error("a scored batch requires preserved workload eligibility results")
        previous = load(args.eligibility / "plan.json")
        assert previous["previous_lock_sha256"] == plan["previous_lock_sha256"]
        plan["eligibility_plan_sha256"] = digest(args.eligibility / "plan.json")
        plan["eligibility"] = {}
        for name in ("APP01", "APP06"):
            diagnostic = f"{name}_same_v180"
            prior_spec = previous["suites"][name].copy()
            prior_spec["binary_sha256"] = prior_spec["binary_sha256"].copy()
            prior_spec["binary_sha256"]["native"] = plan["suites"][name]["binary_sha256"]["native"]
            assert prior_spec == plan["suites"][name]
            assert previous["diagnostics"][diagnostic] == plan["diagnostics"][diagnostic]
            folder = args.eligibility / diagnostic
            result_file = folder / "results.json"
            result = load(result_file)
            assert result["pairs"] == 8 and result["eligible"] == (result["inside"] >= 6)
            assert digest(folder / "samples.jsonl.gz") == result["sample_sha256"]
            plan["eligibility"][diagnostic] = digest(result_file)
            target = args.out.parent / diagnostic
            target.mkdir()
            (target / "results.json").write_bytes(result_file.read_bytes())
    dump(args.out, plan)


if __name__ == "__main__":
    main()
