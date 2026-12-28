"""Measure one native-web TCP workload with checked HTTP responses."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from hashlib import sha256
from http.client import HTTPConnection, HTTPException
from itertools import count
import json
from math import isfinite
from pathlib import Path
from statistics import mean, median
import sys
from threading import Barrier
from time import perf_counter_ns, process_time_ns, sleep


DEFAULT_EVIDENCE = Path(__file__).resolve().parents[1] / "docs/evidence/native-web.json"


@dataclass(frozen=True)
class Request:
    method: str
    path: str
    body: bytes | None = None


def json_body(payload: dict) -> bytes:
    return json.dumps(payload, ensure_ascii=False).encode("utf-8")


WORKLOADS = {
    "fastapi": {
        "health": Request("GET", "/health"),
        "validated-post": Request("POST", "/v1/items/7?q=example", json_body({
            "title": "  Example  ", "price": "12.50", "details": {"labels": ["한글", "rust"]},
        })),
        "invalid-post": Request("POST", "/v1/items/7", json_body({
            "title": " ", "price": "-1", "unexpected": True,
        })),
        "stream": Request("GET", "/stream"),
    },
    "django": {
        "health": Request("GET", "/health/"),
        "orm": Request("GET", "/api/articles/"),
        "template": Request("GET", "/articles/"),
    },
}


class BenchmarkError(Exception):
    pass


class RequestError(BenchmarkError):
    pass


def evidence_for(path: Path, framework: str) -> dict:
    evidence = json.loads(path.read_text(encoding="utf-8"))
    if evidence["schema_version"] != 1 or evidence["all_passed"] is not True:
        raise BenchmarkError("HTTP evidence has an unsupported schema or failed verification")
    run = next(run for run in evidence["runs"] if run["framework"] == framework)
    return {(case["method"], case["path"]): case for case in run["requests"]}


def exchange(args: argparse.Namespace, request: Request, timeout: float) -> tuple[int, int, bytes]:
    headers = {"Connection": "close", "Host": "localhost"}
    if request.body is not None:
        headers["Content-Type"] = "application/json"
    started = perf_counter_ns()
    connection = HTTPConnection(args.host, args.port, timeout=timeout)
    try:
        connection.request(request.method, request.path, body=request.body, headers=headers)
        response = connection.getresponse()
        body = response.read()
        return perf_counter_ns() - started, response.status, body
    except (OSError, HTTPException) as error:
        raise RequestError(f"{request.method} {request.path}: {error}") from error
    finally:
        connection.close()


def latencies_ms(samples: list[int]) -> dict:
    ordered = sorted(samples)
    count = len(ordered)
    return {
        "min": ordered[0] / 1e6,
        "mean": mean(ordered) / 1e6,
        "p50": median(ordered) / 1e6,
        "p95": ordered[(count * 95 + 99) // 100 - 1] / 1e6,
        "p99": ordered[(count * 99 + 99) // 100 - 1] / 1e6,
        "max": ordered[-1] / 1e6,
    }


def phase(name: str) -> None:
    print(json.dumps({"phase": name}), file=sys.stderr, flush=True)


def preflight(args: argparse.Namespace, request: Request) -> tuple[int, bytes]:
    deadline = perf_counter_ns() + int(args.startup_timeout * 1e9)
    timeout = min(args.timeout, args.startup_timeout) if args.startup_timeout else args.timeout
    while True:
        try:
            _, status, body = exchange(args, request, timeout)
            return status, body
        except RequestError:
            remaining = (deadline - perf_counter_ns()) / 1e9
            if remaining <= 0:
                raise
            sleep(min(0.1, remaining))
            remaining = (deadline - perf_counter_ns()) / 1e9
            if remaining <= 0:
                raise
            timeout = min(args.timeout, remaining)


def run(args: argparse.Namespace) -> dict:
    workloads = WORKLOADS[args.framework]
    # The reference stream retains per-request events. Keep it opt-in so the
    # default mixed run does not change the application's live memory over time.
    if args.workload == "mixed":
        chosen = tuple(name for name in workloads if name != "stream")
    else:
        chosen = (args.workload,)
    reference = evidence_for(args.evidence, args.framework)
    expected = {}
    started_preflight = perf_counter_ns()
    for name in chosen:
        request = workloads[name]
        case = reference[(request.method, request.path)]
        status, body = preflight(args, request)
        if (status, len(body), sha256(body).hexdigest()) != (
            case["status"], case["body_bytes"], case["body_sha256"]
        ):
            raise BenchmarkError(f"{name}: preflight response differs from verified HTTP evidence")
        expected[name] = status, body
    if args.preflight_only:
        return {
            "schema_version": 1,
            "framework": args.framework,
            "workload": args.workload,
            "ready": True,
            "preflight_seconds": (perf_counter_ns() - started_preflight) / 1e9,
            "checked_cases": list(chosen),
        }

    def batch(worker: int, limit: int | None, deadline: int | None = None) -> list[tuple[str, int]]:
        samples = []
        indices = count(worker) if limit is None else range(worker, limit, args.concurrency)
        for index in indices:
            if deadline is not None and perf_counter_ns() >= deadline:
                break
            name = chosen[index % len(chosen)]
            elapsed, status, body = exchange(args, workloads[name], args.timeout)
            if (status, body) != expected[name]:
                raise BenchmarkError(f"{name}: response differs from the preflight bytes")
            samples.append((name, elapsed))
        return samples

    def start() -> None:
        phase("load_started")
        clock["wall"] = perf_counter_ns()
        clock["cpu"] = process_time_ns()

    def measured(worker: int) -> tuple[int, list[tuple[str, int]]]:
        barrier.wait()
        deadline = clock["wall"] + int(args.seconds * 1e9) if args.seconds else None
        result = batch(worker, args.requests, deadline)
        return perf_counter_ns(), result

    clock = {}
    barrier = Barrier(args.concurrency, action=start)
    with ThreadPoolExecutor(max_workers=args.concurrency) as pool:
        list(pool.map(lambda worker: batch(worker, args.warmup), range(args.concurrency)))
        batches = list(pool.map(measured, range(args.concurrency)))
        end_cpu = process_time_ns()
        phase("load_finished")

    wall_seconds = (max(end for end, _ in batches) - clock["wall"]) / 1e9
    per_case = {name: [] for name in chosen}
    raw = []
    for _, samples in batches:
        for name, elapsed in samples:
            raw.append(elapsed)
            per_case[name].append(elapsed)
    if not raw:
        raise BenchmarkError("no requests completed within the measurement")
    return {
        "schema_version": 1,
        "framework": args.framework,
        "workload": args.workload,
        "connection": "one HTTP/1.1 TCP connection per request (Connection: close)",
        "concurrency": args.concurrency,
        "warmup_requests": args.warmup,
        "requested_seconds": args.seconds,
        "requests": len(raw),
        "wall_seconds": wall_seconds,
        "requests_per_second": len(raw) / wall_seconds,
        "client_process_cpu_seconds": (end_cpu - clock["cpu"]) / 1e9,
        "latency_ms": latencies_ms(raw),
        "latencies_ns": raw,
        "cases": {
            name: {"requests": len(samples), "latency_ms": latencies_ms(samples)}
            for name, samples in per_case.items() if samples
        },
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--framework", required=True, choices=WORKLOADS)
    parser.add_argument("--workload", default="mixed")
    parser.add_argument("--concurrency", type=int, default=1)
    budget = parser.add_mutually_exclusive_group()
    budget.add_argument("--requests", type=int)
    budget.add_argument("--seconds", type=float)
    parser.add_argument("--warmup", type=int, default=100)
    parser.add_argument("--timeout", type=float, default=10)
    parser.add_argument("--startup-timeout", type=float, default=0)
    parser.add_argument("--preflight-only", action="store_true")
    parser.add_argument("--evidence", type=Path, default=DEFAULT_EVIDENCE)
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("--port must be between 1 and 65535")
    if args.requests is None and args.seconds is None:
        args.requests = 1000
    if args.concurrency < 1 or (args.requests is not None and args.requests < args.concurrency):
        parser.error("--requests must be at least --concurrency, with both positive")
    if args.seconds is not None and (not isfinite(args.seconds) or args.seconds <= 0):
        parser.error("--seconds must be finite and positive")
    if args.warmup < 0 or not isfinite(args.timeout) or args.timeout <= 0:
        parser.error("--warmup must be nonnegative and --timeout positive")
    if not isfinite(args.startup_timeout) or args.startup_timeout < 0:
        parser.error("--startup-timeout must be finite and nonnegative")
    choices = (*WORKLOADS[args.framework], "mixed")
    if args.workload not in choices:
        parser.error(f"--workload must be one of {', '.join(choices)} for {args.framework}")
    try:
        result = run(args)
    except (BenchmarkError, OSError, KeyError, ValueError, StopIteration) as error:
        parser.exit(1, f"benchmark failed: {error}\n")
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
