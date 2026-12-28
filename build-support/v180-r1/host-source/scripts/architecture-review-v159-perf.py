"""Linux PMU measurements for the exported V159 architecture audit probes."""

import argparse
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile


EVENTS = ("cycles", "instructions", "branches", "branch-misses")


def sample(folder, engine, count, cpu, expected):
    command = ([sys.executable, "-I", "-B", str(folder / "main.py"), str(count)] if engine == "cpython"
               else [str(folder / engine)])
    if engine in ("compat", "mixed"):
        command.append(str(count))
    with tempfile.NamedTemporaryFile() as perf_results:
        result = subprocess.run(["taskset", "-c", str(cpu), "perf", "stat", "--no-big-num", "-x", ",",
                                 "-o", perf_results.name, "-e", ",".join(EVENTS), "--", *command],
                                capture_output=True, text=True, input=f"{count}\n", timeout=120)
        if result.returncode or result.stdout.strip() != expected:
            raise RuntimeError(f"{folder.name}/{engine}: exit {result.returncode}, output {result.stdout!r}, stderr {result.stderr!r}")
        lines = Path(perf_results.name).read_text().splitlines()
    counters, running = {}, {}
    for line in lines:
        fields = line.split(",")
        if len(fields) >= 5 and fields[2] in EVENTS:
            event = fields[2]
            if not fields[0].isdigit():
                raise RuntimeError(f"PMU event did not count: {line}")
            counters[event] = int(fields[0])
            running[event] = float(fields[4])
    if set(counters) != set(EVENTS):
        raise RuntimeError(f"Missing PMU events: {lines}")
    return {"counters": counters, "percent_running": running, "raw": lines}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--rounds", type=int, default=7)
    args = parser.parse_args()
    baseline = json.loads((args.input / "results.json").read_text())
    cpu = max(os.sched_getaffinity(0))
    report = {"cpu": cpu, "python": sys.version, "perf": subprocess.check_output(["perf", "--version"], text=True).strip(),
              "rounds": args.rounds, "events": EVENTS, "cases": {}}
    with tempfile.TemporaryDirectory() as temp:
        for name, case in baseline["cases"].items():
            folder = Path(temp) / name
            folder.mkdir()
            shutil.copy2(args.input / name / "main.py", folder / "main.py")
            for engine in case["engines"]:
                if engine != "cpython" and case["engines"][engine]["status"] == "verified":
                    shutil.copyfile(args.input / name / engine, folder / engine)
                    (folder / engine).chmod(0o755)
            count = case["count"]
            engines = {engine: [] for engine, data in case["engines"].items() if data["status"] == "verified"}
            order = list(engines)
            for iteration in range(args.rounds):
                shift = iteration % len(order)
                for engine in order[shift:] + order[:shift]:
                    values = (0, count) if iteration % 2 == 0 else (count, 0)
                    engines[engine].append({str(n): sample(folder, engine, n, cpu, case["expected"][str(n)]) for n in values})
            report["cases"][name] = {engine: {
                "control_median": {e: median(row["0"]["counters"][e] for row in pairs) for e in EVENTS},
                "workload_median": {e: median(row[str(count)]["counters"][e] for row in pairs) for e in EVENTS},
                "paired_delta_median": {e: median(row[str(count)]["counters"][e] - row["0"]["counters"][e] for row in pairs) for e in EVENTS},
                "samples": pairs,
            } for engine, pairs in engines.items()}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
