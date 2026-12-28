"""Build identical Python workloads in each execution mode, then compare them."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
import sys
from time import perf_counter_ns


ROOT = Path(__file__).resolve().parents[1]
SOURCES = ("native-scalar-regions", "native-record-regions", "native-record-projection")
ENGINES = ("cpython", "compat", "mixed", "typed")
PROFILE_ENGINES = ("compat", "mixed")
PROFILE_PREFIX = "pyrustc_language_profile "
COUNT_EXPRESSION = r"(?<=print\(run\()[0-9_]+(?=\)\)  # benchmark-count)"

if os.name == "nt":
    import ctypes
    from ctypes import wintypes

    get_process_times = ctypes.WinDLL("kernel32", use_last_error=True).GetProcessTimes
    get_process_times.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
    get_process_times.restype = wintypes.BOOL
    get_process_cycles = ctypes.WinDLL("kernel32", use_last_error=True).QueryProcessCycleTime
    get_process_cycles.argtypes = [wintypes.HANDLE, ctypes.POINTER(ctypes.c_ulonglong)]
    get_process_cycles.restype = wintypes.BOOL
    class ProcessMemoryCounters(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (field, ctypes.c_size_t) for field in (
                "peak_working_set", "working_set", "quota_peak_paged", "quota_paged",
                "quota_peak_nonpaged", "quota_nonpaged", "pagefile", "peak_pagefile",
            )
        ]

    get_process_memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_process_memory.argtypes = [
        wintypes.HANDLE, ctypes.POINTER(ProcessMemoryCounters), wintypes.DWORD,
    ]
    get_process_memory.restype = wintypes.BOOL

    def cpu_milliseconds(process):
        times = [wintypes.FILETIME() for _ in range(4)]
        if not get_process_times(int(process._handle), *(ctypes.byref(time) for time in times)):
            raise ctypes.WinError(ctypes.get_last_error())
        return sum((time.dwHighDateTime << 32) + time.dwLowDateTime for time in times[2:]) / 10_000

    def cpu_cycles(process):
        cycles = ctypes.c_ulonglong()
        if not get_process_cycles(int(process._handle), ctypes.byref(cycles)):
            raise ctypes.WinError(ctypes.get_last_error())
        return cycles.value

    def peak_working_set_kib(process):
        counters = ProcessMemoryCounters()
        counters.size = ctypes.sizeof(counters)
        if not get_process_memory(int(process._handle), ctypes.byref(counters), counters.size):
            raise ctypes.WinError(ctypes.get_last_error())
        return counters.peak_working_set / 1024

else:
    import resource

    def child_cpu_milliseconds():
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        return (usage.ru_utime + usage.ru_stime) * 1_000


def execute(command):
    if os.name != "nt":
        cpu_start = child_cpu_milliseconds()
    start = perf_counter_ns()
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as process:
        stdout, stderr = process.communicate()
        wall = (perf_counter_ns() - start) / 1_000_000
        cpu = (cpu_milliseconds(process) if os.name == "nt"
               else child_cpu_milliseconds() - cpu_start)
        timing = {"cpu_ms": cpu, "wall_ms": wall}
        if os.name == "nt":
            timing["cpu_cycles"] = cpu_cycles(process)
            timing["peak_working_set_kib"] = peak_working_set_kib(process)
        if process.returncode != 0:
            raise RuntimeError(f"{command!r} exited with {process.returncode}\n{stderr}")
    return stdout.strip(), stderr, timing


def prepare(args, case, count):
    paths = args.output / case / str(count)
    paths.mkdir(parents=True, exist_ok=True)
    template = (ROOT / "benchmarks" / f"{case}.py").read_text(encoding="utf-8")
    source, substitutions = re.subn(COUNT_EXPRESSION, str(count), template)
    if substitutions != 1:
        raise ValueError(f"Expected one benchmark-count marker in {case}")
    (paths / "main.py").write_text(source, encoding="utf-8")
    modes = [(engine, False) for engine in args.engines if engine not in ("cpython", "rust")]
    modes.extend((engine, True) for engine in PROFILE_ENGINES if engine in args.engines)
    for engine, profile in modes:
        binary = paths / binary_name(engine, profile)
        env = os.environ.copy()
        env.pop("PYRUSTC_SEMANTIC_IR", None)
        env.pop("PYRUSTC_EMIT_LANGUAGE_PROFILE", None)
        env.pop("PYRUSTC_TRACE_NATIVE_FUNCTIONS", None)
        if engine == "compat":
            env["PYRUSTC_SEMANTIC_IR"] = "0"
        if profile:
            env["PYRUSTC_EMIT_LANGUAGE_PROFILE"] = "1"
        command = [str(args.compiler), "build", str(paths / "main.py"), "-O", "-o", str(binary)]
        if engine != "typed":
            command.append("--compat-native")
        result = subprocess.run(command, env=env, capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(result.stderr)
        if result.stderr:
            (paths / f"{binary.stem}.log").write_text(result.stderr, encoding="utf-8")
    if "rust" in args.engines:
        binary = paths / binary_name("rust", False)
        config = case.removeprefix("native-").replace("-", "_")
        command = [
            str(args.rustc), "--edition", "2024", "-O", "-C", "overflow-checks=yes",
            "--cfg", config, str(ROOT / "benchmarks/native-regions-reference.rs"),
            "-o", str(binary),
        ]
        subprocess.run(command, env=dict(os.environ, PYRUSTC_BENCH_COUNT=str(count)), check=True)


def binary_name(engine, profile):
    return engine + ("-profile" if profile else "") + (".exe" if os.name == "nt" else "")


def sample(args, case, count, engine, profile=False):
    paths = args.output / case / str(count)
    command = ([sys.executable, "-I", "-B", str(paths / "main.py")] if engine == "cpython"
               else [str(paths / binary_name(engine, profile))])
    stdout, stderr, timing = execute(command)
    if not profile:
        return int(stdout), timing
    lines = [line for line in stderr.splitlines() if line.startswith(PROFILE_PREFIX)]
    if len(lines) != 1:
        raise RuntimeError(f"Expected one language profile for {case}/{engine}, got {lines}")
    return int(stdout), {key: int(value) for key, value in
                         (field.split("=") for field in lines[0][len(PROFILE_PREFIX):].split())}


def compare(args, case):
    counts = (0, args.count)
    expected = {count: sample(args, case, count, "cpython")[0] for count in counts}
    observations = {engine: [] for engine in args.engines}
    for iteration in range(args.rounds):
        order = iteration % len(args.engines)
        for engine in args.engines[order:] + args.engines[:order]:
            pair = {}
            inputs = counts if iteration % 2 == 0 else counts[::-1]
            for count in inputs:
                result, timing = sample(args, case, count, engine)
                if result != expected[count]:
                    raise ValueError(f"{case}/{engine}/{count} returned {result}, expected {expected[count]}")
                pair[str(count)] = timing
            observations[engine].append(pair)
    metrics = tuple(next(iter(observations.values()))[0]["0"])
    engines = {}
    for engine, pairs in observations.items():
        engines[engine] = {
            "samples": pairs,
            "control_median": {metric: median(p["0"][metric] for p in pairs) for metric in metrics},
            "workload_median": {metric: median(p[str(args.count)][metric] for p in pairs) for metric in metrics},
            "paired_delta_median": {
                metric: median(p[str(args.count)][metric] - p["0"][metric] for p in pairs)
                for metric in metrics if metric != "peak_working_set_kib"
            },
        }
    for engine in PROFILE_ENGINES:
        if engine not in engines:
            continue
        for count in counts:
            result, profile = sample(args, case, count, engine, profile=True)
            if result != expected[count]:
                raise ValueError(f"Wrong profiled checksum for {case}/{engine}/{count}")
            engines[engine].setdefault("profile", {})[str(count)] = profile
        profile = engines[engine]["profile"]
        engines[engine]["profile_delta"] = {
            key: value - profile["0"][key] for key, value in profile[str(args.count)].items()
        }
    return {"checksums": expected, "engines": engines}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--rustc", type=lambda path: Path(path).resolve(),
                        help="also compile and compare the hand-written Rust workloads")
    parser.add_argument("--output", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--count", type=int, default=50_000)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--case", choices=SOURCES, action="append", dest="cases")
    parser.add_argument("--engine", choices=ENGINES + ("rust",), action="append", dest="engines")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--build-only", action="store_true")
    mode.add_argument("--measure-only", action="store_true")
    args = parser.parse_args()
    if args.count <= 0 or args.rounds <= 0:
        parser.error("--count and --rounds must be positive")
    args.cases = tuple(dict.fromkeys(args.cases)) if args.cases else SOURCES
    args.engines = (tuple(dict.fromkeys(args.engines)) if args.engines
                    else ENGINES + (("rust",) if args.rustc else ()))
    if "rust" in args.engines and not args.rustc:
        parser.error("--engine rust requires --rustc")
    if not args.measure_only:
        for case in args.cases:
            for count in (0, args.count):
                prepare(args, case, count)
    if not args.build_only:
        payload = {
            "platform": platform.platform(),
            "cpython": sys.version,
            "compiler": str(args.compiler),
            "count": args.count,
            "rounds": args.rounds,
            "generated_optimize": "-O",
            "rustc": str(args.rustc) if args.rustc else None,
            "cases": {},
        }
        for case in args.cases:
            result = compare(args, case)
            payload["cases"][case] = result
            (args.output / "results.json").write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
            print(case, {engine: round(data["paired_delta_median"]["wall_ms"], 3)
                         for engine, data in result["engines"].items()}, flush=True)


if __name__ == "__main__":
    main()
