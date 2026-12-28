"""Summarize measured HTTP capacity and estimate Fargate compute costs."""

from __future__ import annotations

import argparse
from decimal import Decimal
from itertools import groupby
import json
from math import ceil, isfinite
from pathlib import Path
from statistics import median


FARGATE_PRICING = "https://aws.amazon.com/fargate/pricing/"
FARGATE_TASK_SIZES = (
    "https://docs.aws.amazon.com/AmazonECS/latest/developerguide/"
    "fargate-tasks-services.html#task-cpu-memory"
)
CPU_SECOND_USD = Decimal("0.000011244")
GIB_SECOND_USD = Decimal("0.000001235")
MONTH_HOURS = 730
GIB = 1024**3


def monthly_compute_cost(replicas: int, task_gib: int) -> float:
    seconds = MONTH_HOURS * 3600
    return float(replicas * seconds * (CPU_SECOND_USD + task_gib * GIB_SECOND_USD))


def usable_p95(load: dict) -> float | None:
    latency = load["latency_ms"]
    p95 = latency["p95"] if latency else None
    if p95 is not None and (not isfinite(p95) or p95 < 0):
        raise ValueError("p95 must be finite and nonnegative")
    errors = sum(load[key] for key in ("failed_requests", "dropped_requests", "expired_requests"))
    if load["offered_requests"] == 0 or load["completed_requests"] != load["offered_requests"] or errors:
        return None
    return p95


def route_p95(loads: list[dict]) -> dict[str, float]:
    worst = {}
    for load in loads:
        for name, case in load.get("cases", {}).items():
            if case.get("latency_ms"):
                p95 = case["latency_ms"]["p95"]
                worst[name] = max(p95, worst.get(name, p95))
    return worst


def summarize_rate(rate: int, trials: list[dict], repeats: int) -> dict:
    loads = [trial["load"] for trial in trials]
    servers = [trial["server"] for trial in trials]
    repeats_seen = [trial["repeat"] for trial in trials]
    p95s = [usable_p95(load) for load in loads]
    observed_p95s = [load["latency_ms"]["p95"] for load in loads if load["latency_ms"]]
    complete = len(repeats_seen) == repeats and len(set(repeats_seen)) == repeats
    all_verified = complete and None not in p95s
    cpu_ms_per_request = [
        server["cpu_usage_usec"] / (1_000 * load["completed_requests"])
        for server, load in zip(servers, loads, strict=True)
        if load["completed_requests"]
    ]
    return {
        "rate": rate,
        "repeats_observed": len(trials),
        "all_repeats_verified": all_verified,
        "offered_requests": sum(load["offered_requests"] for load in loads),
        "completed_requests": sum(load["completed_requests"] for load in loads),
        "failed_requests": sum(load["failed_requests"] for load in loads),
        "dropped_requests": sum(load["dropped_requests"] for load in loads),
        "expired_requests": sum(load["expired_requests"] for load in loads),
        "worst_p95_ms": max(observed_p95s, default=None),
        "worst_route_p95_ms": route_p95(loads),
        "median_completion_rps": median(load["completion_requests_per_second"] for load in loads),
        "median_completion_rps_in_window": median(
            load["completion_requests_per_second_in_window"] for load in loads
        ),
        "median_server_cpu_seconds": median(server["cpu_usage_usec"] for server in servers) / 1_000_000,
        "median_server_user_cpu_seconds": median(server["cpu_user_usec"] for server in servers) / 1_000_000,
        "median_server_system_cpu_seconds": median(server["cpu_system_usec"] for server in servers) / 1_000_000,
        "median_server_cpu_ms_per_verified_request": median(cpu_ms_per_request) if cpu_ms_per_request else None,
        "max_rss_kib": max(server["rss_kib"] for server in servers),
        "peak_rss_kib": max(server["peak_rss_kib"] for server in servers),
        "max_cgroup_memory_peak_bytes": max(server["memory_peak_bytes"] for server in servers),
    }


def sizing_at_target(
    measured: list[dict], ready: dict, traffic_rps: int, limit_ms: float, min_replicas: int,
) -> dict:
    passing = [
        row for row in measured if row["all_repeats_verified"] and row["worst_p95_ms"] <= limit_ms
    ]
    if not passing:
        return {"p95_limit_ms": limit_ms, "status": "no_passing_tested_rate"}
    selected = passing[-1]
    rate = selected["rate"]
    higher_tested = next((row["rate"] for row in measured if row["rate"] > rate), None)
    # Cgroup high water includes file cache and application startup, unlike PID 1 RSS.
    peak_bytes = max(ready["memory_peak_bytes"], selected["max_cgroup_memory_peak_bytes"])
    # Reserve 125% of measured memory, rounded up to a legal 1 vCPU Fargate size.
    task_gib = max(2, (5 * peak_bytes + 4 * GIB - 1) // (4 * GIB))
    replicas = max(min_replicas, ceil(traffic_rps / rate))
    fits_fargate = task_gib <= 8
    return {
        "p95_limit_ms": limit_ms,
        "status": "estimated" if fits_fargate else "no_matching_fargate_task",
        "passing_rate_per_replica_rps": rate,
        "next_higher_tested_rate_rps": higher_tested,
        "worst_p95_ms_at_passing_rate": selected["worst_p95_ms"],
        "median_cpu_ms_per_verified_request": selected["median_server_cpu_ms_per_verified_request"],
        "observed_cgroup_memory_peak_bytes": peak_bytes,
        "task_memory_gib_with_headroom": task_gib,
        "replicas_estimated": replicas,
        "modeled_rps_per_replica": traffic_rps / replicas,
        "monthly_task_usd": monthly_compute_cost(1, task_gib) if fits_fargate else None,
        "monthly_fargate_compute_usd": monthly_compute_cost(replicas, task_gib) if fits_fargate else None,
    }


def build_report(experiment: dict) -> dict:
    protocol = experiment["protocol"]
    traffic_rps = protocol["traffic_rps"]
    limits = protocol["p95_limits_ms"]
    minimum = protocol["min_replicas"]
    repeats = protocol["repeats"]
    if not limits or any(limit <= 0 or not isfinite(limit) for limit in limits):
        raise ValueError("p95 limits must be positive and finite")
    if traffic_rps <= 0 or minimum < 1 or repeats < 1:
        raise ValueError("the design traffic, replica floor and repeat count must be positive")

    results = []
    for run in experiment["runs"]:
        ordered_trials = sorted(run["trials"], key=lambda trial: trial["rate"])
        measured = [
            summarize_rate(rate, list(group), repeats)
            for rate, group in groupby(ordered_trials, key=lambda trial: trial["rate"])
        ]
        result = {
            key: run[key]
            for key in ("framework", "implementation", "image", "image_id", "ready", "server_stop_ok")
        }
        result["measured_rates"] = measured
        result["sizing"] = [
            sizing_at_target(measured, run["ready"], traffic_rps, limit, minimum)
            for limit in limits
        ]
        results.append(result)

    return {
        "schema_version": 1,
        "protocol": protocol,
        "all_servers_stop_ok": all(run["server_stop_ok"] for run in experiment["runs"]),
        "cost_model": {
            "service": "AWS Fargate on-demand task compute",
            "region": "us-east-1",
            "platform": "Linux/x86",
            "vcpu_per_task": 1,
            "monthly_hours": MONTH_HOURS,
            "usd_per_vcpu_second": str(CPU_SECOND_USD),
            "usd_per_gib_second": str(GIB_SECOND_USD),
            "pricing_verified_on": "2026-12-14",
            "pricing_source": FARGATE_PRICING,
            "task_size_source": FARGATE_TASK_SIZES,
            "memory_headroom_percent": 25,
            "memory_basis": "Observed server cgroup peak at startup or selected load, whichever is larger.",
            "capacity_basis": (
                "Highest tested offered rate where every repeat verifies all responses, "
                "has zero errors or drops, and meets the overall p95 limit."
            ),
            "replica_basis": (
                "Uniform traffic split across the larger of the configured replica floor and the "
                "ceiling of target traffic divided by proven per-replica rate. "
                "The estimate assumes the local test capacity transfers to each task."
            ),
            "exclusions": [
                "Database, storage, load balancer, network, logs, taxes and discounts",
                "Additional capacity for failures, traffic skew and autoscaling delay",
            ],
        },
        "results": results,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--include-abnormal-shutdown", action="store_true",
                        help="report complete timed trials and retain abnormal server shutdown flags")
    args = parser.parse_args()

    experiment = json.loads(args.results.read_text(encoding="utf-8"))
    if ("all_servers_stop_ok" not in experiment or not experiment.get("finished_at_utc")
            or any("server_stop_ok" not in run for run in experiment["runs"])):
        parser.error("the experiment must finish its measured trials and record server stop status")
    if experiment["all_servers_stop_ok"] is not True and not args.include_abnormal_shutdown:
        parser.error("a server did not shut down cleanly, use --include-abnormal-shutdown to review the completed trials")
    report = build_report(experiment)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    for row in report["results"]:
        for sizing in row["sizing"]:
            limit = sizing["p95_limit_ms"]
            name = f"{row['framework']}/{row['implementation']} p95 <= {limit:g} ms"
            rate = sizing.get("passing_rate_per_replica_rps")
            cost = sizing.get("monthly_fargate_compute_usd")
            if rate is None:
                print(f"{name} | no tested rate met the target")
            elif cost is None:
                print(f"{name} | {rate:g} req/s | no matching Fargate task size")
            else:
                replicas = sizing["replicas_estimated"]
                task_gib = sizing["task_memory_gib_with_headroom"]
                print(f"{name} | {rate:g} req/s | {replicas} tasks x {task_gib} GiB | ${cost:,.2f}/month")


if __name__ == "__main__":
    main()
