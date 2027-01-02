"""Run the pre-registered version-relative mixed CPU and RSS comparison."""

from argparse import ArgumentParser
import gzip
import json
import os
from pathlib import Path
import runpy

from harness import digest, dump, load, pin_pair


def run(plan_path, out):
    plan = load(plan_path)
    spec = plan["mixed"]
    diagnostic = plan["diagnostic"]
    assert os.uname().release == plan["kernel"]
    pin_pair(*plan["cpus"])
    for record in [*spec["programs"].values(), spec["corpus"], spec["driver"]]:
        assert digest(record["path"]) == record["sha256"], record["path"]
    out.mkdir()
    dump(out / "protocol.json", {"plan": digest(plan_path), "suite": spec})
    driver = runpy.run_path(spec["driver"]["path"])
    corpus = load(spec["corpus"]["path"])
    approved = spec["programs"]["approved"]["path"]
    paths = {"candidate": spec["programs"]["native"]["path"], "approved": approved}

    def sample(binary, label):
        return driver["measure"](binary, [], out / f"{label}.log", corpus, spec["requests"],
                                 cpu=plan["cpus"][0])

    aa = []
    raw_aa = out / "aa-samples.jsonl.gz"
    with gzip.open(raw_aa, "xt", encoding="utf-8") as raw:
        for index, order in enumerate(diagnostic["order"], 1):
            rows = {arm: sample(approved, f"aa-{index}-{arm}") for arm in order}
            raw.write(json.dumps(rows) + "\n")
            a, b = (rows[arm]["cpu_ns"] for arm in ("reference-a", "reference-b"))
            aa.append(a / b if min(a, b) >= spec["minimum_cpu_ns"] else None)
            print(f"mixed A/A {index}/8", flush=True)
    low, high = diagnostic["range"]
    inside = sum(ratio is not None and low <= ratio <= high for ratio in aa)
    qualified = None not in aa and inside >= diagnostic["minimum_inside"]
    dump(out / "eligibility.json", {"eligible": qualified, "inside": inside, "pairs": len(aa),
                                   "ratios": aa, "samples_sha256": digest(raw_aa)})
    if not qualified:
        dump(out / "results.json", {"status": "NOT_RUN", "reason": "A/A ineligible"})
        return

    pairs = []
    raw_file = out / "samples.jsonl.gz"
    with gzip.open(raw_file, "xt", encoding="utf-8") as raw:
        for index, order in enumerate(spec["order"], 1):
            rows = {arm: sample(paths[arm], f"pair-{index}-{arm}") for arm in order}
            raw.write(json.dumps(rows) + "\n")
            raw.flush()
            pairs.append(rows)
            print(f"mixed scored {index}/30", flush=True)
    for record in spec["programs"].values():
        assert digest(record["path"]) == record["sha256"]
    result = {}
    for metric, field in (("cpu", "cpu_ns"), ("rss", "peak_kib")):
        eligible = metric != "cpu" or all(row[field] >= spec["minimum_cpu_ns"]
                                         for pair in pairs for row in pair.values())
        bounds = driver["upper_interval"]([row["candidate"][field] / row["approved"][field]
                                          for row in pairs]) if eligible else None
        limit = plan["limits"][f"relative_{metric}_ratio_upper"]
        result[metric] = {"interval": bounds, "limit": limit,
                          "verdict": driver["decision"](bounds, limit) if bounds else "UNRESOLVED"}
    dump(out / "results.json", {plan.get("relative_result_key", "relative_v120"): result, "pairs": len(pairs),
                                "sample_sha256": digest(raw_file)})


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    run(args.plan, args.out)
