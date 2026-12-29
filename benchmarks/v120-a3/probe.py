"""Short serial A8 comparisons. Keep allocator instrumentation out of timings."""

import argparse
import math
import os
from pathlib import Path
import re
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "release-v110"))
from catalogs import workload
from harness import digest, dump, peak_rss, pin_pair, process_clock, server


REQUESTS = 8192
LANES = 4
ORDER = (
    ("before", "after", "rust"),
    ("after", "rust", "before"),
    ("rust", "before", "after"),
)
COUNTERS = ("allocations", "reallocations", "allocated_bytes", "copy_calls", "copy_bytes")


def command(app, arm, binary):
    if arm == "rust":
        return [binary, app, "{port}"]
    return [binary, "--listen", "127.0.0.1:{port}"]


def cpu_ticks(pid):
    # Parenthesized comm can itself contain spaces or parentheses.
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(stat[11]), int(stat[12])


def sample(app, argv, log):
    def run(case, index):
        started = time.perf_counter_ns()
        case.run(port)
        latency[index] = time.perf_counter_ns() - started

    def remember(case):
        final.append(case)

    latency = [0] * REQUESTS
    final = []
    with server(argv, log, 4) as (port, pid):
        clock = process_clock(pid)
        user, system = cpu_ticks(pid)
        cpu_before = time.clock_gettime_ns(clock)
        wall_before = time.perf_counter_ns()
        workload(app, REQUESTS, LANES, run, remember)
        wall = time.perf_counter_ns() - wall_before
        cpu = time.clock_gettime_ns(clock) - cpu_before
        user_after, system_after = cpu_ticks(pid)
        peak = peak_rss(pid)
        assert len(final) == 1
        final[0].run(port)
    assert min(latency) > 0
    return {
        "requests": len(latency), "cpu_ns": cpu,
        "user_ticks": user_after - user, "system_ticks": system_after - system,
        "wall_ns": wall, "p95_ns": sorted(latency)[math.ceil(0.95 * REQUESTS) - 1],
        "max_rss_kib": peak,
    }


def counters(app, argv, library, log, active):
    with server(["/usr/bin/env", f"LD_PRELOAD={library}", *argv], log, 4) as (port, _):
        if active:
            workload(app, REQUESTS, LANES, lambda case, _: case.run(port), lambda _: None)
    match = re.search(r"p2l-counts (\d+) (\d+) (\d+) (\d+) (\d+)", log.read_text())
    if match is None:
        raise RuntimeError(f"missing allocator report in {log}")
    return dict(zip(COUNTERS, map(int, match.groups()), strict=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--source-id", required=True)
    parser.add_argument("--counter-library", type=Path)
    args = parser.parse_args()
    args.out.mkdir()
    pin_pair(4, 6)
    assert "LD_PRELOAD" not in os.environ
    metrics = {
        "scope": "unscored TCP; Linux guest CPU affinity only; fresh process per arm",
        "source_id": args.source_id, "requests": REQUESTS, "lanes": LANES,
        "order": ORDER, "ticks_per_second": os.sysconf("SC_CLK_TCK"),
        "kernel": os.uname().release, "apps": {},
    }
    for app in ("a8a", "a8b"):
        binaries = {"before": args.before / app, "after": args.after / app, "rust": args.rust}
        manifest = {arm: digest(path) for arm, path in binaries.items()}
        commands = {arm: command(app, arm, path) for arm, path in binaries.items()}
        result = {"binaries_sha256": manifest, "timed": [], "counted": {}}
        metrics["apps"][app] = result
        for pair, order in enumerate(ORDER, 1):
            row = {}
            for arm in order:
                row[arm] = sample(app, commands[arm], args.out / f"{app}-{arm}-{pair}.log")
            result["timed"].append(row)
            dump(args.out / "probe.json", metrics)
        if args.counter_library:
            for arm, argv in commands.items():
                idle = counters(app, argv, args.counter_library, args.out / f"{app}-{arm}-idle.log", False)
                busy = counters(app, argv, args.counter_library, args.out / f"{app}-{arm}-counted.log", True)
                result["counted"][arm] = {"idle": idle, "busy": busy}
        assert manifest == {arm: digest(path) for arm, path in binaries.items()}
        dump(args.out / "probe.json", metrics)
        print(app, [
            {arm: round(sample["cpu_ns"] / REQUESTS / 1000, 2) for arm, sample in pair.items()}
            for pair in result["timed"]
        ], flush=True)


if __name__ == "__main__":
    main()
