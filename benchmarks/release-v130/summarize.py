"""Collect completed loopback decisions without counting missing gates as passes."""

from argparse import ArgumentParser
from collections import Counter
from pathlib import Path

from harness import digest, dump, load


RUST = ("cpu", "rss", "p95", "throughput")
RELATIVE = ("cpu", "rss")


def collect(plan_path, scored):
    plan = load(plan_path)
    rows = {}
    counts = {"rust": Counter(), "relative_v120": Counter()}
    for name, suite in [*plan["pending"].items(), ("mixed", plan["mixed"])]:
        directory = scored / name
        result = directory / "results.json"
        receipt = load(result) if result.is_file() else {"status": "PENDING"}
        row = {"receipt": receipt}
        for field in ("eligibility", "latency-eligibility"):
            path = directory / f"{field}.json"
            if path.is_file():
                row[field] = load(path)
        if name == "mixed":
            expected = {"relative_v120": RELATIVE}
        elif "approved" in suite["programs"]:
            expected = {"rust": RUST, "relative_v120": RELATIVE}
        else:
            expected = {"rust": RUST}
        for group, metrics in expected.items():
            values = receipt.get(group, {})
            for metric in metrics:
                verdict = values.get(metric, {}).get("verdict", receipt.get("status", "MISSING"))
                counts[group][verdict] += 1
        rows[name] = row
    assert sum(counts["rust"].values()) == 44 and sum(counts["relative_v120"].values()) == 20
    return {"plan_sha256": digest(plan_path), "counts": counts, "workloads": rows}


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("scored", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    dump(args.out, collect(args.plan, args.scored))
