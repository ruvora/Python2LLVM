"""Score the locked 30 pairs after the PostgreSQL same-binary qualification."""
import gzip
import json
from statistics import median

from catalogs import interval
from harness import digest, dump
from postgresql import sample, verify_plan


def verdict(values, threshold, lower):
    lo, hi = interval(values)
    passed = lo >= threshold if lower else hi <= threshold
    failed = hi < threshold if lower else lo > threshold
    return {"interval": [lo, hi], "limit": threshold, "median": median(values),
            "ratios": values, "verdict": "PASS" if passed else "FAIL" if failed else "UNRESOLVED"}


def phases(plan, role, folder, label, raw):
    samples = {}
    for phase in ("cpu", "latency"):
        row = sample(plan, role, plan[f"{phase}_phase"], folder, f"{label}-{phase}")
        raw.write(json.dumps({"sample": label, "phase": phase, **row}) + "\n")
        raw.flush()
        samples[phase] = {key: value for key, value in row.items() if key != "latencies_ns"}
    return samples


def qualifies_cpu(row, plan):
    return row["cpu"]["app_cpu_ns"] >= plan["minimum_application_cpu_ns"]


def score(plan, plan_path, folder):
    aa_path = folder / "aa.jsonl.gz"
    ratios = {"cpu": [], "latency": []}
    with gzip.open(aa_path, "xt", encoding="utf-8") as raw:
        for number, order in enumerate(plan["aa_order"], 1):
            rows = {arm: phases(plan, "rust", folder, f"aa-{number:02}-{arm}", raw) for arm in order}
            a, b = rows["a"], rows["b"]
            if qualifies_cpu(a, plan) and qualifies_cpu(b, plan):
                ratios["cpu"].append(a["cpu"]["app_cpu_ns"] / b["cpu"]["app_cpu_ns"])
            ratios["latency"].append(a["latency"]["p95_ns"] / b["latency"]["p95_ns"])
            print(f"PostgreSQL A/A {number}/8", flush=True)
    eligibility = {}
    for metric, observed in ratios.items():
        lo, hi = plan[f"aa_{metric}_band"]
        inside = sum(lo <= value <= hi for value in observed)
        eligibility[metric] = {"pairs": len(observed), "inside": inside, "ratios": observed,
                               "eligible": len(observed) == len(plan["aa_order"]) and inside >= plan["aa_required"]}
    dump(folder / "eligibility.json", {"aa_sha256": digest(aa_path), "metrics": eligibility})
    if not all(row["eligible"] for row in eligibility.values()):
        dump(folder / "results.json", {"status": "NOT_RUN", "reason": "PostgreSQL A/A ineligible"})
        return

    samples_path = folder / "samples.jsonl.gz"
    pairs = []
    with gzip.open(samples_path, "xt", encoding="utf-8") as raw:
        for number, order in enumerate(plan["paired_order"], 1):
            measured = {}
            for role in order:
                rows = phases(plan, role, folder, f"pair-{number:02}-{role}", raw)
                cpu = rows["cpu"]
                measured[role] = {
                    "app_cpu_ns": cpu["app_cpu_ns"] if qualifies_cpu(rows, plan) else None,
                    "app_rss_kib": cpu["app_rss_kib"],
                    "p95_ns": rows["latency"]["p95_ns"],
                    "throughput_rps": (cpu["requests"] * 1e9 / cpu["wall_ns"]
                                       if cpu["p95_ns"] <= plan["throughput_slo_p95_ns"] else None),
                    "postgres_cpu_ns": cpu["postgres_cpu_ns"],
                    "postgres_peak_sampled_aggregate_rss_kib": cpu["postgres_peak_sampled_aggregate_rss_kib"],
                }
            pairs.append(measured)
            print(f"PostgreSQL scored {number}/30", flush=True)
    verify_plan(plan)
    result = {}
    for metric, (field, numerator, denominator, limit, lower) in plan["gates"].items():
        values = [(row[numerator][field], row[denominator][field]) for row in pairs]
        result[metric] = (verdict([a / b for a, b in values], limit, lower) if all(a and b for a, b in values)
                          else {"verdict": "UNRESOLVED", "reason": "arm below the CPU floor or above the throughput SLO"})
    dump(folder / "results.json", {
        "plan_sha256": digest(plan_path), "sample_sha256": digest(samples_path), "pairs": pairs, "rust": result,
    })
