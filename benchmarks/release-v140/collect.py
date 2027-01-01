"""Assemble a gate table from frozen receipts without treating pending work as passing."""
from argparse import ArgumentParser
from collections import Counter
from pathlib import Path

from harness import digest, dump, load


def read(path):
    return load(path) if path.is_file() else {}


def collect(root, external):
    audit = load(root / "impact.json")
    external_results = read(external / "results.json")
    gates = []
    for gate in audit["gates"]:
        group, workload, metric = (gate[key] for key in ("group", "workload", "metric"))
        observed = {}
        if gate["status"] == "EQUIVALENT":
            result = "EQUIVALENT"
        elif gate["status"] == "PRIOR_FAIL":
            result = "FAIL"
        else:
            receipt = (external_results.get(workload, {}) if group == "external"
                       else read(root / "scored" / workload / "results.json"))
            observed = receipt.get("rust" if group == "external" else group, {}).get(metric, {})
            result = observed.get("verdict", receipt.get("status", "PENDING"))
        gates.append({**gate, "verdict": result, **({"measurement": observed} if observed else {})})
    pg = read(root / "postgresql-score/results.json")
    for metric in ("cpu", "rss", "p95", "throughput"):
        result = pg.get("rust", {}).get(metric, {})
        gates.append({"group": "postgresql", "workload": "users-mixed", "metric": metric,
                      "verdict": result.get("verdict", pg.get("status", "PENDING")),
                      **({"measurement": result} if result else {})})
    counts = {}
    for group in ("rust", "relative_v130", "external", "postgresql"):
        counts[group] = dict(Counter(gate["verdict"] for gate in gates if gate["group"] == group))
    return {"candidate_receipt_sha256": audit["candidate"], "audit_sha256": digest(root / "impact.json"),
            "counts": counts, "gates": gates}


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for name in ("root", "external", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    dump(args.output, collect(args.root, args.external))
