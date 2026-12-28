"""Schedule a fixed-rate mix of the reference HTTP requests and verify every reply."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from hashlib import sha256
import json
from math import isfinite
from pathlib import Path
from queue import Full, Queue
import runpy
from threading import Barrier
from time import perf_counter_ns, process_time_ns, sleep, time_ns


SHARED = runpy.run_path(str(Path(__file__).with_name("benchmark-web-load.py")))
WORKLOADS = SHARED["WORKLOADS"]
NS_PER_SECOND = 1_000_000_000
CPU_FIELDS = {
    "usage_usec": "cpu_usage_usec",
    "user_usec": "cpu_user_usec",
    "system_usec": "cpu_system_usec",
    "throttled_usec": "cpu_throttled_usec",
    "nr_throttled": "cpu_nr_throttled",
}


@dataclass(slots=True)
class Attempt:
    case: str
    outcome: str
    dispatch_ns: int | None = None
    latency_ns: int | None = None
    completed_at_ns: int | None = None
    error: str | None = None


def wait_until(due: int) -> int:
    now = perf_counter_ns()
    while now < due:
        sleep((due - now) / NS_PER_SECOND)
        now = perf_counter_ns()
    return now


def signature(status: int, body: bytes) -> tuple[int, int, str]:
    return status, len(body), sha256(body).hexdigest()


def verify(args: argparse.Namespace, case_names: tuple[str, ...]) -> dict:
    workloads = WORKLOADS[args.framework]
    reference = SHARED["evidence_for"](args.evidence, args.framework)
    expected = {}
    for name in case_names:
        request = workloads[name]
        case = reference[request.method, request.path]
        seal = case["status"], case["body_bytes"], case["body_sha256"]
        status, body = SHARED["preflight"](args, request)
        if signature(status, body) != seal:
            raise SHARED["BenchmarkError"](f"{name}: preflight response differs from sealed evidence")
        expected[name] = seal
    for index in range(args.warmup):
        name = case_names[index % len(case_names)]
        _, status, body = SHARED["exchange"](args, workloads[name], args.timeout)
        if signature(status, body) != expected[name]:
            raise SHARED["BenchmarkError"](f"{name}: warmup response differs from sealed evidence")
    return expected


def attempt(args: argparse.Namespace, name: str, scheduled_ns: int, seal: tuple) -> Attempt:
    request = WORKLOADS[args.framework][name]
    dispatch_ns = perf_counter_ns() - scheduled_ns
    remaining = args.timeout - dispatch_ns / NS_PER_SECOND
    if remaining <= 0:
        return Attempt(name, "expired")
    try:
        _, status, body = SHARED["exchange"](args, request, remaining)
    except SHARED["RequestError"] as error:
        return Attempt(name, "failed", dispatch_ns, error=str(error))
    if signature(status, body) != seal:
        return Attempt(name, "failed", dispatch_ns, error=f"{name}: response differs from sealed evidence")
    completed = perf_counter_ns()
    return Attempt(name, "completed", dispatch_ns, completed - scheduled_ns, completed)


def statistics(samples: list[int]) -> dict | None:
    return SHARED["latencies_ms"](samples) if samples else None


def cgroup_path(process: str) -> str:
    for line in Path(f"/proc/{process}/cgroup").read_text(encoding="utf-8").splitlines():
        if line.startswith("0::/"):
            return line[3:]
    raise SHARED["BenchmarkError"]("server telemetry needs a visible cgroup v2 hierarchy")


def server_cgroup() -> Path:
    group = cgroup_path("1")
    if group == "/" or group == cgroup_path("self"):
        raise SHARED["BenchmarkError"]("PID 1 must be the server in a separate cgroup")
    return Path("/sys/fs/cgroup") / group.lstrip("/")


def cpu_stat(group: Path) -> dict[str, int]:
    fields = dict(line.split() for line in (group / "cpu.stat").read_text(encoding="utf-8").splitlines())
    return {field: int(fields[field]) for field in CPU_FIELDS}


def server_stats(group: Path, before: dict[str, int]) -> dict:
    after = cpu_stat(group)
    quota, period = (group / "cpu.max").read_text(encoding="utf-8").split()
    status = dict(line.split(":", 1) for line in Path("/proc/1/status").read_text(encoding="utf-8").splitlines())
    return {
        **{key: after[field] - before[field] for field, key in CPU_FIELDS.items()},
        "cpu_quota_usec": int(quota),
        "cpu_period_usec": int(period),
        "rss_kib": int(status["VmRSS"].split()[0]),
        "peak_rss_kib": int(status["VmHWM"].split()[0]),
        "memory_current_bytes": int((group / "memory.current").read_text(encoding="utf-8")),
        "memory_peak_bytes": int((group / "memory.peak").read_text(encoding="utf-8")),
    }


def summarize(outcomes: list[Attempt]) -> dict:
    counts = {f"{name}_requests": 0 for name in ("completed", "failed", "dropped", "expired")}
    for outcome in outcomes:
        counts[f"{outcome.outcome}_requests"] += 1
    return {
        "offered_requests": len(outcomes),
        "launched_requests": counts["completed_requests"] + counts["failed_requests"],
        **counts,
        "latency_ms": statistics([result.latency_ns for result in outcomes if result.latency_ns is not None]),
    }


def run(args: argparse.Namespace) -> dict:
    # `stream` retains response events in the reference app. Use the same three
    # work items as the original throughput benchmark, in declaration order.
    names = args.workloads or tuple(name for name in WORKLOADS[args.framework] if name != "stream")
    expected = verify(args, names)
    group = server_cgroup() if args.measure_server else None
    pending = Queue(maxsize=args.max_queue)
    ready = Barrier(args.workers + 1)

    def worker() -> list[Attempt]:
        results = []
        ready.wait()
        while (item := pending.get()) is not None:
            name, due = item
            results.append(attempt(args, name, due, expected[name]))
        return results

    offered_requests = args.rate * args.seconds
    outcomes = []
    scheduler_lateness = []
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        workers = [pool.submit(worker) for _ in range(args.workers)]
        ready.wait()
        server_start = cpu_stat(group) if group is not None else None
        cpu_start = process_time_ns()
        realtime_start = time_ns()
        start = perf_counter_ns()
        for index in range(offered_requests):
            due = start + index * NS_PER_SECOND // args.rate
            scheduler_lateness.append(wait_until(due) - due)
            name = names[index % len(names)]
            try:
                pending.put_nowait((name, due))
            except Full:
                outcomes.append(Attempt(name, "dropped"))
        deadline = start + args.seconds * NS_PER_SECOND
        wait_until(deadline)
        for _ in workers:
            pending.put(None)
        for future in workers:
            outcomes.extend(future.result())
        finish = perf_counter_ns()
        realtime_finish = time_ns()
        cpu_finish = process_time_ns()
        server = server_stats(group, server_start) if group is not None else None

    wall_seconds = (finish - start) / NS_PER_SECOND
    totals = summarize(outcomes)
    completed_in_window = sum(
        result.completed_at_ns is not None and result.completed_at_ns < deadline for result in outcomes
    )
    result = {
        "schema_version": 1,
        "framework": args.framework,
        "case_order": names,
        "mix": "equal-weight sequential round robin",
        "connection": "one HTTP/1.1 TCP connection per request (Connection: close)",
        "warmup_requests": args.warmup,
        "requested_seconds": args.seconds,
        "workers": args.workers,
        "max_queue": args.max_queue,
        "request_timeout_seconds": args.timeout,
        "offered_requests_per_second": args.rate,
        **totals,
        "wall_seconds": wall_seconds,
        "measurement_monotonic_ns": [start, finish],
        "measurement_realtime_ns": [realtime_start, realtime_finish],
        "completion_requests_per_second": totals["completed_requests"] / wall_seconds,
        "completed_in_window_requests": completed_in_window,
        "completion_requests_per_second_in_window": completed_in_window / args.seconds,
        "scheduler_lateness_ms": statistics(scheduler_lateness),
        "dispatch_lateness_ms": statistics([result.dispatch_ns for result in outcomes if result.dispatch_ns is not None]),
        "client_process_cpu_seconds": (cpu_finish - cpu_start) / NS_PER_SECOND,
        "error_samples": [result.error for result in outcomes if result.error is not None][:8],
        "cases": {name: summarize([result for result in outcomes if result.case == name]) for name in names},
    }
    if server is not None:
        result["server"] = server
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--framework", choices=WORKLOADS, required=True)
    parser.add_argument("--workloads", nargs="+", help="optional ordered subset of the sealed workloads")
    parser.add_argument("--evidence", type=Path, default=SHARED["DEFAULT_EVIDENCE"])
    parser.add_argument("--rate", type=int, required=True, help="total scheduled requests per second")
    parser.add_argument("--seconds", type=int, default=10, help="fixed duration of offered traffic")
    parser.add_argument("--workers", type=int, default=16, help="maximum simultaneous connections")
    parser.add_argument("--max-queue", type=int, help="maximum queued arrivals, defaults to four per worker")
    parser.add_argument("--timeout", type=float, default=2, help="seconds allowed from scheduled arrival")
    parser.add_argument("--startup-timeout", type=float, default=0)
    parser.add_argument("--warmup", type=int, default=3, help="total verified warmup requests after preflight")
    parser.add_argument("--measure-server", action="store_true", help="sample Linux PID 1 and its separate cgroup v2")
    args = parser.parse_args()
    if args.workloads and (len(set(args.workloads)) != len(args.workloads)
                           or not set(args.workloads) <= WORKLOADS[args.framework].keys()):
        parser.error("workloads must be distinct and belong to the selected framework")
    if args.max_queue is None:
        args.max_queue = 4 * args.workers
    if not 1 <= args.port <= 65535 or min(args.rate, args.seconds, args.workers, args.max_queue) <= 0:
        parser.error("port, rate, duration, workers, and queue size must be valid and positive")
    if not isfinite(args.timeout) or args.timeout <= 0:
        parser.error("timeout must be finite and positive")
    if args.warmup < 0 or not isfinite(args.startup_timeout) or args.startup_timeout < 0:
        parser.error("warmup and startup timeout must be nonnegative")
    try:
        result = run(args)
    except (SHARED["BenchmarkError"], OSError, KeyError, ValueError, StopIteration) as error:
        parser.exit(1, f"capacity benchmark failed: {error}\n")
    print(json.dumps(result, ensure_ascii=False, allow_nan=False))


if __name__ == "__main__":
    main()
