"""Compare measured container operations after preparing their inputs."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import sys


SOURCE = Path(__file__).resolve().parents[1] / "benchmarks/container_scaling.py"
CASES = ("list-iteration", "list-reverse", "tuple-iteration", "list-index-and-len",
         "dict-iteration", "set-iteration")
METHODS = ("list-element", "list-length", "list-pop", "list-count", "list-find", "list-remove",
           "dict-lookup", "set-membership")


def trial(command, case, count, *, profiled=False):
    result = subprocess.run([*command, case, str(count)], capture_output=True, text=True,
                            encoding="utf-8", check=True, timeout=120)
    checksum, elapsed = map(int, result.stdout.splitlines())
    expected = count * (count - 1) // 2
    if case == "list-index-and-len":
        expected += count * count
    elif case == "list-length":
        expected = count * count
    elif case == "set-membership":
        expected = count
    elif case == "list-count":
        expected = int(count != 0)
    elif case in {"list-find", "list-remove"}:
        expected = count - 1
    if checksum != expected or elapsed < 0:
        raise RuntimeError(f"{case}/{count}: expected {expected}, got {checksum}")
    if profiled:
        prefix = "pyrustc_language_profile "
        profile, = [line.removeprefix(prefix) for line in result.stderr.splitlines() if line.startswith(prefix)]
        return {key: int(value) for key, value in (part.split("=", 1) for part in profile.split())}
    if result.stderr:
        raise RuntimeError(result.stderr)
    return elapsed


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", required=True, type=Path)
    parser.add_argument("--after", required=True, type=Path)
    parser.add_argument("--profiled", type=Path)
    parser.add_argument("--methods", action="store_true")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--size", type=int, action="append")
    parser.add_argument("--repetitions", type=int, default=3)
    options = parser.parse_args()
    source = SOURCE.with_name("container_methods.py") if options.methods else SOURCE
    cases = METHODS if options.methods else CASES
    sizes = options.size or [512, 1024, 2048, 4096]
    if any(size <= 0 for size in sizes) or options.repetitions <= 0:
        parser.error("sizes and repetitions must be positive")
    python = getattr(sys, "_base_executable", sys.executable)
    before, after = (path.resolve(strict=True) for path in (options.before, options.after))
    engines = [
        ("cpython", [python, "-I", "-B", str(source)]),
        ("before", [str(before)]),
        ("after", [str(after)]),
    ]
    profiled = [str(options.profiled.resolve(strict=True))] if options.profiled else None
    rows = {"python": sys.version, "source_sha256": sha256(source), "sizes": sizes,
            "repetitions": options.repetitions,
            "before_sha256": sha256(before), "after_sha256": sha256(after),
            "profiled_sha256": sha256(profiled[0]) if profiled else None,
            "clock": "inside each process, after input construction, with equal digest checks",
            "cases": {}, "passed": False}
    try:
        for case in cases:
            rows["cases"][case] = case_rows = {}
            for count in sizes:
                timings = {engine: [] for engine, _ in engines}
                for repeat in range(options.repetitions):
                    for offset in range(len(engines)):
                        engine, command = engines[(repeat + offset) % len(engines)]
                        timings[engine].append(trial(command, case, count))
                median = {engine: statistics.median(samples) for engine, samples in timings.items()}
                case_rows[str(count)] = {"samples_ns": timings, "median_ns": median}
                print(case, count, {engine: round(value / 1e6, 3) for engine, value in median.items()}, flush=True)
            if profiled and case not in {"list-find", "list-remove"}:
                baseline = trial(profiled, case, 0, profiled=True)
                largest = trial(profiled, case, max(sizes), profiled=True)
                case_rows["profile_delta_largest_minus_empty"] = {key: largest[key] - baseline[key] for key in baseline}
        rows["passed"] = True
    finally:
        with options.output.open("x", encoding="utf-8", newline="\n") as output:
            json.dump(rows, output, indent=2)
            output.write("\n")


if __name__ == "__main__":
    main()
