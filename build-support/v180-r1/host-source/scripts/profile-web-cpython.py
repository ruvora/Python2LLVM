"""Collect thread-CPU cProfile spans from the unchanged CPython web server."""

from __future__ import annotations

import argparse
import cProfile
import json
from pathlib import Path
import pstats
import runpy
import signal
import sys
from time import perf_counter_ns, thread_time_ns


PROFILE_PREFIX = "PYRUSTC_CPROFILE "
DEFAULT_SERVER = Path("/src/benchmarks/web/serve-cpython.py")


def phase(filename: str, function: str) -> str:
    path = filename.replace("\\", "/")
    if "/compat/web/apps/" in path:
        return "reference_app"
    if "/pydantic/" in path or "/pydantic_core/" in path or "pydantic_core" in function:
        return "pydantic_validation_and_serialization"
    if "/fastapi/" in path:
        return "fastapi_routing_and_dependencies"
    if "/starlette/" in path or "/anyio/" in path:
        return "asgi_middleware_and_responses"
    if "/django/template/" in path:
        return "django_template"
    if "/django/db/" in path or "/sqlite3/" in path or "sqlite3." in function:
        return "django_orm_and_sqlite"
    if "/django/" in path:
        return "django_request_and_middleware"
    if "/json/" in path or "_json." in function:
        return "json_encoding_and_decoding"
    http_paths = ("/uvicorn/", "/h11/", "/wsgiref/", "/asyncio/", "/http/server.py",
                  "/socketserver.py", "/socket.py", "/selectors.py")
    if any(package in path for package in http_paths) or any(
        builtin in function for builtin in ("_socket.", "select.epoll", "_asyncio.")
    ):
        return "http_transport_and_scheduler"
    return "other"


def profile_snapshot(profile, segment: int, framework: str, wall_ns: int, thread_cpu_ns: int) -> dict:
    stats = pstats.Stats(profile)
    phases = {}
    rows = []
    for (filename, line, function), (primitive, calls, self_seconds, cumulative_seconds, _) in stats.stats.items():
        group = phase(filename, function)
        phases[group] = phases.get(group, 0.0) + self_seconds
        rows.append({
            "filename": filename, "line": line, "function": function, "phase": group,
            "calls": calls, "primitive_calls": primitive,
            "self_thread_cpu_seconds": self_seconds, "cumulative_thread_cpu_seconds": cumulative_seconds,
        })
    return {
        "schema_version": 1, "segment": segment, "framework": framework, "pid_scope": "server main thread",
        "wall_seconds": wall_ns / 1e9, "thread_cpu_seconds": thread_cpu_ns / 1e9,
        "profiled_thread_cpu_seconds": stats.total_tt, "total_calls": stats.total_calls,
        "phases_self_thread_cpu_seconds": dict(sorted(phases.items(), key=lambda item: -item[1])),
        "functions": sorted(rows, key=lambda row: -row["self_thread_cpu_seconds"]),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("framework", choices=("fastapi", "django"))
    parser.add_argument("port", type=int)
    parser.add_argument("host")
    parser.add_argument("--server", type=Path, default=DEFAULT_SERVER)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("the signal-controlled server profiler requires Linux")

    active = None
    segment = 0

    def start(_signal, _frame):
        nonlocal active, segment
        if active is not None:
            return
        segment += 1
        profile = cProfile.Profile(thread_time_ns, 1e-9)
        print(f"PYRUSTC_CPROFILE_START {segment}", flush=True)
        active = profile, perf_counter_ns(), thread_time_ns()
        profile.enable()

    def stop(_signal=None, _frame=None):
        nonlocal active
        if active is None:
            return
        profile, wall_started, cpu_started = active
        profile.disable()
        active = None
        snapshot = profile_snapshot(profile, segment, args.framework, perf_counter_ns() - wall_started,
                                    thread_time_ns() - cpu_started)
        print(PROFILE_PREFIX + json.dumps(snapshot, separators=(",", ":"), allow_nan=False), flush=True)

    signal.signal(signal.SIGUSR1, start)
    signal.signal(signal.SIGUSR2, stop)
    sys.argv = [str(args.server), args.framework, str(args.port), args.host]
    try:
        runpy.run_path(str(args.server), run_name="__main__")
    finally:
        stop()


if __name__ == "__main__":
    main()
