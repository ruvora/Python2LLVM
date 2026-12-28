"""Record an informational cold-process Python comparison for the A8 workloads."""

from argparse import ArgumentParser
from importlib.metadata import version
from pathlib import Path
import platform
import statistics
import sys

from catalogs import FIXED_REQUESTS, run_sample
from harness import digest, dump, pin_pair


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--server-cpu", required=True, type=int)
    parser.add_argument("--load-cpu", required=True, type=int)
    args = parser.parse_args()
    pin_pair(args.server_cpu, args.load_cpu)
    args.out.mkdir()
    server_python = args.out / "python-reference"
    server_python.symlink_to(sys.executable)
    catalog = Path(__file__).with_name("catalogs.py")
    versions = {name: version(name) for name in ("fastapi", "pydantic", "pydantic-core", "uvicorn")}
    summary = {"interpreter": platform.python_implementation(), "version": sys.version,
               "versions": versions, "corpus_driver": digest(catalog), "requests_per_run": FIXED_REQUESTS,
               "offered_requests_per_second": 512, "concurrency": 16, "process_warmup_requests": 0,
               "cpus": [args.server_cpu, args.load_cpu], "apps": {}}
    for app in ("a8a", "a8b"):
        command = [server_python, "-B", catalog, "serve", app, args.stage / "apps" / app, "{port}"]
        rows = []
        for index in range(3):
            row = run_sample(command, app, args.out / f"{app}-{index}.log", args.server_cpu,
                             FIXED_REQUESTS, 16, 512)
            dump(args.out / f"{app}-{index}.json", row)
            rows.append(row)
        valid = all(row["valid"] == row["requests"] and not row["state_error"] for row in rows)
        summary["apps"][app] = {"valid_requests": sum(row["valid"] for row in rows),
                                "requests": FIXED_REQUESTS * len(rows), "raw_contract_match": valid}
        if valid:
            summary["apps"][app].update(
                cpu_ms_per_request=statistics.median(row["cpu_ns"] / row["requests"] / 1e6 for row in rows),
                peak_rss_mib=statistics.median(row["rss_kib"] / 1024 for row in rows),
                p95_ms=statistics.median(row["p95_ns"] / 1e6 for row in rows),
                completed_per_second=statistics.median(row["valid"] * 1e9 / row["wall_ns"] for row in rows),
            )
    dump(args.out / "reference.json", summary)


if __name__ == "__main__":
    main()
