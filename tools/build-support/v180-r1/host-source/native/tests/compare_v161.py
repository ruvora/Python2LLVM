"""Compare a native compiler release with the previous release and Rust controls on Linux."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import sys
import time

from benchmark import CASES, cpu_pin, rss_probe, run, save, summarize


RSS_CASES = {"empty", "record-update", "fixed-projection"}


def build(folder, sources, baseline, compiler, current):
    folder.mkdir(parents=True, exist_ok=True)
    rows = {}
    for name in (*CASES, "empty"):
        source = sources / f"{name}.py"
        assert source.read_bytes() == (baseline / source.name).read_bytes(), source
        output = folder / f"{name}-v{current}"
        start = time.perf_counter_ns()
        subprocess.run([compiler, "build", source, "-O2", "-o", output], check=True)
        rows[name] = json.loads(Path(f"{output}.json").read_text())
        rows[name]["full_build_wall_ns"] = time.perf_counter_ns() - start
        rows[name]["elf_bytes"] = output.stat().st_size
        assert rows[name]["runtime_services"] == [] and rows[name]["compiler"] == f"0.{current}.0"
        assert "pyr_v1_" not in subprocess.check_output(["nm", output], text=True)
    save(folder / "build.json", rows)


def commands_for(folder, baseline, name, current):
    engines = (f"v{current - 1}", f"v{current}", "rust")
    return {mode: [(folder if mode == engines[1] else baseline) / f"{name}-{mode}"] for mode in engines}


def order(i, engines):
    shift = i // 2 % len(engines)
    rotated = engines[shift:] + engines[:shift]
    return rotated[::-1] if i % 2 else rotated


def checked_outputs(rows):
    assert all(row["status"] == 0 for row in rows.values()), rows
    assert len({row["output"] for row in rows.values()}) == 1, rows


def gate(folder, baseline, count, current):
    cpu = cpu_pin()
    old, new = f"v{current - 1}", f"v{current}"
    cpu_regression, rss_regression = f"{old}_cpu_ratio", f"{old}_rss_ratio"
    release = {"cpu": cpu, "samples_per_case": count, "cases": {}}
    for name in (*CASES, "empty"):
        commands = commands_for(folder, baseline, name, current)
        engines = tuple(commands)
        n = 0 if name == "empty" else 80_000_000
        calibrated = name == "empty"
        if n:
            for invalid in (b"", b"\n", b"9223372036854775808\n"):
                outcomes = [subprocess.run(command, input=invalid, capture_output=True, timeout=10) for command in commands.values()]
                assert all(outcome.returncode == 1 and not outcome.stdout for outcome in outcomes)
                assert len({outcome.stderr for outcome in outcomes}) == 1, outcomes
        while n:
            initial = [run(command, n)["cpu_ns"] - run(command, 0)["cpu_ns"]
                       for _ in range(3) for command in commands.values()]
            if min(initial) >= 70_000_000:
                calibrated = True
                break
            if n >= 400_000_000:
                break
            n = min(n * 2, 400_000_000)
        row = {"iterations": n}
        if n:
            pairs = []
            for index in range(count):
                ordered = order(index, engines)
                samples = {mode: {"baseline": run(commands[mode], 0), "kernel": run(commands[mode], n)} for mode in ordered}
                for scenario in ("baseline", "kernel"):
                    checked_outputs({mode: value[scenario] for mode, value in samples.items()})
                pairs.append(samples)
            times = {mode: [pair[mode]["kernel"]["cpu_ns"] - pair[mode]["baseline"]["cpu_ns"] for pair in pairs] for mode in engines}
            row["cpu_pairs"] = pairs
            row["kernel_median_ns"] = {mode: statistics.median(values) for mode, values in times.items()}
            row["rust_cpu_efficiency"] = summarize([r / v for r, v in zip(times["rust"], times[new])], 0.90, True)
            row[cpu_regression] = summarize([v / o for v, o in zip(times[new], times[old])], 1.05, False)
            if not calibrated or any(min(values) < 50_000_000 for values in times.values()):
                for metric in ("rust_cpu_efficiency", cpu_regression):
                    row[metric]["verdict"] = "MEASUREMENT_UNRESOLVED"
        if name in RSS_CASES:
            probe = baseline / "peak-rss"
            pairs = [{mode: rss_probe(probe, commands[mode], n) for mode in order(index, engines)} for index in range(count)]
            assert all(len({sample["output"] for sample in pair.values()}) == 1 for pair in pairs)
            rss = {mode: [pair[mode]["peak_rss_kib"] for pair in pairs] for mode in engines}
            row["rss_pairs"] = pairs
            row["rss_median_kib"] = {mode: statistics.median(values) for mode, values in rss.items()}
            row["rust_rss_ratio"] = summarize([v / r for v, r in zip(rss[new], rss["rust"])], 1.20, False)
            row[rss_regression] = summarize([v / o for v, o in zip(rss[new], rss[old])], 1.10, False)
        release["cases"][name] = row
        save(folder / "gate.json", release)
        print(name, n, {key: value for key, value in row.items() if isinstance(value, dict)}, flush=True)
    release["passed"] = all(value["verdict"] == "PASS" for row in release["cases"].values()
                            for value in row.values() if isinstance(value, dict) and "verdict" in value)
    save(folder / "gate.json", release)
    return release["passed"]


def cross(folder, baseline, sources, current):
    assert sys.version_info[:3] == (3, 14, 8), sys.version
    result = {"cpu": cpu_pin(), "iterations": 20_000, "samples_per_case": 7, "cases": {}}
    for name in (*CASES, "empty"):
        commands = commands_for(folder, baseline, name, current)
        commands["cpython"] = [sys.executable, "-I", "-B", sources / f"{name}.py"]
        modes = tuple(commands)
        n = result["iterations"] if name != "empty" else 0
        samples = []
        memory = []
        for index in range(7):
            current = {mode: run(commands[mode], n) for mode in order(index, modes)}
            checked_outputs(current)
            samples.append(current)
            memory_rows = {mode: rss_probe(baseline / "peak-rss", commands[mode], n) for mode in order(index, modes)}
            assert all(memory_rows[mode]["output"] == current[mode]["output"] for mode in modes)
            memory.append(memory_rows)
        result["cases"][name] = {
            "cpu_median_ns": {mode: statistics.median(row[mode]["cpu_ns"] for row in samples) for mode in modes},
            "rss_median_kib": {mode: statistics.median(row[mode]["peak_rss_kib"] for row in memory) for mode in modes},
            "cpu_samples": samples, "rss_samples": memory,
        }
    save(folder / "cross.json", result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["build", "gate", "cross"])
    parser.add_argument("output", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("--sources", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--samples", type=int, default=15)
    parser.add_argument("--current", type=int, default=161)
    options = parser.parse_args()
    folder, baseline = options.output.resolve(), options.baseline.resolve()
    if options.action == "build":
        build(folder, options.sources.resolve(), baseline, options.compiler.resolve(), options.current)
    elif options.action == "gate":
        if options.samples < 15: parser.error("the release gate requires at least 15 samples per case")
        if not gate(folder, baseline, options.samples, options.current): raise SystemExit(1)
    else:
        cross(folder, baseline, options.sources.resolve(), options.current)
