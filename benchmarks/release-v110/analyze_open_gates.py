"""Recalculate open v1.1.0-r1 gates from preserved samples without running workloads."""

from argparse import ArgumentParser
from collections import Counter
import gzip
import json
from math import ceil
from pathlib import Path
from statistics import median

from catalogs import interval
from harness import digest, dump, load


def inputs(folder):
    protocol = load(folder / "protocol.json")
    result = load(folder / "results.json")
    raw = folder / "samples.jsonl.gz"
    assert digest(raw) == result["samples"]
    assert len(protocol["order"]) == 30
    return protocol, result, raw


def batches(raw):
    with gzip.open(raw, "rt", encoding="utf-8") as source:
        yield from map(json.loads, source)


def median_span(values):
    return {"min": min(values), "median": median(values), "max": max(values)}


def paired(values, order, cap):
    assert len(values) == len(order) == 30
    return {
        "ratio": median_span(values),
        "pairs_above_boundary": sum(value > cap for value in values),
        "pairs_below_boundary": sum(value < cap for value in values),
        "median_by_first_arm": {
            arm: median(value for value, arms in zip(values, order) if arms[0] == arm)
            for arm in sorted({arms[0] for arms in order})
        },
    }


def rows_by_round(raw, select, order):
    rounds = {i: {} for i in range(1, 31)}
    for row in batches(raw):
        data = select(row)
        if data is None:
            continue
        trial = rounds[row["round"]]
        assert row["arm"] not in trial
        trial[row["arm"]] = data
    assert [list(trial) for trial in rounds.values()] == order
    return list(rounds.values())


def catalog(folder, app):
    protocol, result, raw = inputs(folder)
    order = protocol["order"]
    rounds = rows_by_round(raw, lambda row: row["data"] if row["phase"] == "cpu" else None, order)
    for trial in rounds:
        assert all(row["valid"] == row["requests"] == protocol["phases"]["cpu"][0]
                   and row["state_error"] is None for row in trial.values())
    cpu = [trial["rust"]["cpu_ns"] / trial["native"]["cpu_ns"] for trial in rounds]
    rss = [trial["native"]["rss_kib"] / trial["rust"]["rss_kib"] for trial in rounds]
    under = {
        arm: [{"pair": i, "cpu_ns": trial[arm]["cpu_ns"]} for i, trial in enumerate(rounds, 1)
              if trial[arm]["cpu_ns"] < protocol["min_cpu_ns"]]
        for arm in ("native", "rust")
    }
    assert result["gates"]["cpu"]["interval"] == (None if any(under.values()) else list(interval(cpu)))
    assert result["gates"]["rss"]["interval"] == list(interval(rss))
    return {
        "app": app,
        "samples": result["samples"],
        "valid_requests_per_arm": sum(trial["native"]["valid"] for trial in rounds),
        "cpu_efficiency": paired(cpu, order, 0.90),
        "cpu_ns_by_arm": {arm: median_span([trial[arm]["cpu_ns"] for trial in rounds]) for arm in under},
        "cpu_under_minimum_by_arm": under,
        "rss_ratio": paired(rss, order, 1.20),
        "rss_kib_by_arm": {arm: dict(sorted(Counter(t[arm]["rss_kib"] for t in rounds).items())) for arm in under},
        "rss_delta_kib": median_span([trial["native"]["rss_kib"] - trial["rust"]["rss_kib"] for trial in rounds]),
    }


def p95(values):
    return sorted(values)[ceil(len(values) * 0.95) - 1]


def auth(folder):
    protocol, result, raw = inputs(folder)
    order = [[arm for arm in arms if arm != "approved"] for arms in protocol["order"]]
    rounds = rows_by_round(raw, lambda row: row["phases"].get("latency"), order)
    p95_by_arm = {}
    expected_count = protocol["conditions"]["latency"][0]
    for arm in ("native", "rust"):
        first, tail, full = [], [], []
        for trial in rounds:
            raw_requests = trial[arm]["request_samples"]
            assert trial[arm]["valid"] == len(raw_requests) == expected_count
            assert all(row["outcome"] == "valid" for row in raw_requests)
            first.append(p95([row["first_byte_ns"] for row in raw_requests]))
            tail.append(p95([row["latency_ns"] - row["first_byte_ns"] for row in raw_requests]))
            full.append(p95([row["latency_ns"] for row in raw_requests]))
            assert full[-1] == trial[arm]["latency"]["p95_ns"]
        p95_by_arm[arm] = {"first": first, "body_tail": tail, "end_to_end": full}
    native, rust = [p95_by_arm[arm]["end_to_end"] for arm in ("native", "rust")]
    ratios = [a / b for a, b in zip(native, rust)]
    gate = result["against_rust"]["p95"]
    assert gate["interval"] == list(interval(ratios))
    return {
        "samples": result["samples"],
        "p95_ratio": paired(ratios, order, gate["limit"]),
        "median_p95_ns": {arm: {phase: median(values) for phase, values in phases.items()}
                          for arm, phases in p95_by_arm.items()},
        "over_boundary": [{"pair": i, "ratio": ratio,
                           "native_p95_ns": native[i - 1], "rust_p95_ns": rust[i - 1],
                           "native_first_byte_p95_ns": p95_by_arm["native"]["first"][i - 1],
                           "native_p95_ns_by_status": {key.rsplit(" ", 1)[-1]: record["p95_ns"]
                                                        for key, record in rounds[i - 1]["native"]["by_type"].items()}}
                          for i, ratio in enumerate(ratios, 1) if ratio > gate["limit"]],
    }


def cpu_workload(folder, minimum_ns):
    protocol, result, raw = inputs(folder)
    order = protocol["order"]
    rounds = rows_by_round(raw, lambda row: row["phases"], order)
    candidate, approved = [], []
    for pair in rounds:
        for arm, output in (("native", candidate), ("approved", approved)):
            phases = pair[arm]
            data = [phases[key] for key in ("cpu_rss", "cpu_reset") if key in phases]
            assert len(data) == protocol["APP06_cpu_resets"]
            cpu = sum(row["cpu_ns"] for row in data)
            assert cpu >= minimum_ns and all(row["valid"] == row["requests"] for row in data)
            output.append(cpu / sum(row["requests"] for row in data))
    gate = result["against_v180"]["cpu"]
    ratios = [a / b for a, b in zip(candidate, approved)]
    assert gate["interval"] == list(interval(ratios))
    return {"samples": result["samples"], "cpu_ratio": paired(ratios, order, gate["limit"]),
            "median_cpu_ns_per_request": {"native": median(candidate), "approved": median(approved)}}


def historical_cpu(folder):
    protocol, result, raw = inputs(folder)
    order = protocol["order"]
    rounds = list(batches(raw))
    assert [list(trial) for trial in rounds] == order
    for trial in rounds:
        assert all(row["cpu_ns"] >= protocol["minimum_cpu_ns"]
                   and len(row["latency_ns"]) == protocol["requests"] for row in trial.values())
    ratios = [trial["candidate"]["cpu_ns"] / trial["approved"]["cpu_ns"] for trial in rounds]
    gate = result["gates"]["cpu"]
    assert gate["interval"] == list(interval(ratios))
    return {"samples": result["samples"], "cpu_ratio": paired(ratios, order, gate["limit"])}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    stage = args.stage
    lock = load(stage / "v180/pyrustc-v180/evidence/prior/measurement-lock.json")

    def formal(name):
        return stage / "formal" / name / name

    evidence = {
        "catalogs": {app: catalog(formal(app), app) for app in ("a8a", "a8b")},
        "auth_p95": auth(formal("APP03")),
        "relative_cpu": {
            app: cpu_workload(formal(app), lock["workloads"][app]["cpu_rss"]["minimum_process_cpu_ns"])
            for app in ("APP01", "APP06", "APP07")
        },
        "historical_relative_cpu": historical_cpu(stage / "relative-service"),
    }
    dump(args.output, evidence)


if __name__ == "__main__":
    main()
