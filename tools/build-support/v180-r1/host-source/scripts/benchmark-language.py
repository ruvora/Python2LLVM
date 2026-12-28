"""Measure language operations, emit MIR, and check every returned checksum."""

import argparse
import json
import os
from pathlib import Path
import platform
import runpy
import statistics
import subprocess
import sys
import time


ROOT = Path(__file__).resolve().parents[1]
BASE = runpy.run_path(str(ROOT / "scripts/compare-benchmarks.py"))
CASES = runpy.run_path(str(ROOT / "benchmarks/language_cases.py"))
TOOLCHAIN = BASE["TOOLCHAIN"]
RUSTC = Path.home() / ".cargo/bin/rustc.exe"
REFERENCE = ROOT / "benchmarks/language_reference.rs"


def toolchain_environment():
    path = Path(subprocess.check_output([str(RUSTC), TOOLCHAIN, "--print", "sysroot"], text=True).strip())
    env = os.environ.copy()
    env.pop("PYRUSTC_EMIT_LANGUAGE_PROFILE", None)
    folders = [path / "bin", path / "lib/rustlib/x86_64-pc-windows-gnu/bin"]
    env["PATH"] = os.pathsep.join([*(str(folder) for folder in folders), env["PATH"]])
    return env


def compile_artifact(command, log, env):
    started = time.perf_counter()
    run = subprocess.run([str(part) for part in command], cwd=ROOT, env=env,
                         capture_output=True, text=True, encoding="utf-8", timeout=180)
    elapsed = time.perf_counter() - started
    log.write_text(run.stdout + run.stderr, encoding="utf-8")
    return {"seconds": elapsed, "exit_code": run.returncode, "command": [str(part) for part in command],
            "log": str(log)}


def require(build):
    if build["exit_code"]:
        raise RuntimeError(Path(build["log"]).read_text(encoding="utf-8"))


def engine(name, command, argument_driver=False, inner_clock=False):
    return {"name": name, "command": command, "argument_driver": argument_driver,
            "inner_clock": argument_driver or inner_clock}


def timings(engines, count, oracle, repetitions):
    samples = {entry["name"]: [] for entry in engines}
    for index in range(repetitions + 1):
        for position in range(len(engines)):
            entry = engines[(index + position) % len(engines)]
            command = [str(part) for part in entry["command"]]
            if entry["argument_driver"]:
                command.append(str(count))
            started = time.perf_counter_ns()
            process = subprocess.Popen(command, env=BASE["environment"](entry["name"] != "cpython"),
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                output, error = process.communicate(f"{count}\n".encode(), timeout=45)
                elapsed = time.perf_counter_ns() - started
                peak = BASE["peak_memory"](process)
            except subprocess.TimeoutExpired:
                process.kill()
                process.communicate()
                raise
            values = output.decode().splitlines()
            if (process.returncode or error or len(values) != 1 + entry["inner_clock"] or values[0] != str(oracle)):
                raise RuntimeError(f"{entry['name']}: exit={process.returncode}, stdout={output!r}, stderr={error!r}")
            if index:
                samples[entry["name"]].append({"process_ms": elapsed / 1e6, "peak_working_set_bytes": peak,
                                              "kernel_ms": int(values[1]) / 1e6 if entry["inner_clock"] else None})
    return {name: {"median_ms": statistics.median(row["process_ms"] for row in values),
                   "kernel_median_ms": statistics.median(row["kernel_ms"] for row in values) if values[0]["kernel_ms"] is not None else None,
                   "samples": values} for name, values in samples.items()}


def counters(binary, case, count):
    env = BASE["environment"](True)
    result = subprocess.run([str(binary), str(count)], env=env,
                            capture_output=True, text=True, encoding="utf-8", timeout=60, check=True)
    expected = CASES["expected"](case, count)
    output = result.stdout.splitlines()
    assert len(output) == 2 and output[0] == str(expected), result.stdout
    prefix = "pyrustc_language_profile "
    lines = [line.removeprefix(prefix) for line in result.stderr.splitlines() if line.startswith(prefix)]
    assert len(lines) == 1, result.stderr
    return {key: int(value) for key, value in (piece.split("=", 1) for piece in lines[0].split())}


def measure(case, options, folder, env):
    folder.mkdir()
    python = folder / "workload.py"
    compat_python = folder / "workload-compat.py"
    kernel = CASES["SOURCES"][case].lstrip()
    # The typed backend uses the declared field directly. The Python specimen
    # uses a slot descriptor, since its attribute protocol remains observable.
    native_kernel = kernel.replace('    __slots__ = ("value",)\n', "") if case in {"objects", "fields"} else kernel
    if case == "async":
        kernel = kernel.removeprefix("import asyncio\n\n").replace(
            "    return asyncio.run(calculate(count))\n",
            "    try:\n        calculate(count).send(None)\n"
            "    except StopIteration as completed:\n        return completed.value\n"
            "    raise RuntimeError('an immediate coroutine suspended')\n",
        )
    python.write_text(native_kernel + CASES["STDIN_DRIVER"], encoding="utf-8")
    compat_python.write_text(kernel + CASES["ARGUMENT_DRIVER"], encoding="utf-8")
    cpython = engine("cpython", [options.python, "-I", "-B", compat_python], argument_driver=True)
    engines = [cpython]
    report = {"sources": {str(source): BASE["sha"](source) for source in (python, compat_python)},
              "native_uses_declared_field_layout": case in {"objects", "fields"},
              "native_uses_asyncio_driver": case == "async", "builds": {}}
    variants = [("compat", options.compiler, ["--compat-native"]), ("native", options.compiler, [])]
    if options.before:
        variants.insert(0 if list(CASES["SOURCES"]).index(case) % 2 == 0 else 1,
                        ("compat-before", options.before, ["--compat-native"]))
    for name, compiler, flags in variants:
        exe = folder / f"{name}.exe"
        source = compat_python if flags else python
        # The same application flags, fresh output, and a fresh compiler process apply to both revisions.
        build = compile_artifact([compiler, "build", source, *flags, "-O", "-o", exe], folder / f"{name}-build.log", env)
        report["builds"][name] = build
        if name == "native" and build["exit_code"]:
            build["diagnostic"] = Path(build["log"]).read_text(encoding="utf-8").splitlines()[:8]
            continue
        require(build)
        engines.append(engine(name, [exe], argument_driver=bool(flags)))
        mir = folder / f"{name}.mir"
        result = compile_artifact([compiler, "inspect", source, *flags, "--emit", "mir", "-o", mir],
                                  folder / f"{name}-mir.log", env)
        require(result)
        build.update(mir=str(mir), executable_sha256=BASE["sha"](exe))
    exe = folder / "rust.exe"
    rust = compile_artifact([RUSTC, TOOLCHAIN, "--edition=2024", "-O", "-C", "overflow-checks=yes", REFERENCE, "-o", exe],
                            folder / "rust-build.log", dict(env, PYRUSTC_LANGUAGE_CASE=case))
    require(rust)
    report["builds"]["rust"] = rust
    engines.append(engine("rust", [exe], inner_clock=True))
    oracle = CASES["expected"](case, options.count)
    report.update(checksum=oracle, timings=timings(engines, options.count, oracle, options.repetitions))
    exe = folder / "profile.exe"
    profile = compile_artifact([options.compiler, "build", compat_python, "--compat-native", "-O", "-o", exe],
                               folder / "profile-build.log", dict(env, PYRUSTC_EMIT_LANGUAGE_PROFILE="1"))
    require(profile)
    without_work = counters(exe, case, 0)
    with_work = counters(exe, case, options.count)
    report["compat_activity"] = {"count_zero": without_work, "count_workload": with_work,
                                 "difference": {key: value - without_work[key] for key, value in with_work.items()}}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--compiler", default=ROOT / "target/debug/pyrustc.exe", type=Path)
    parser.add_argument("--before", type=Path)
    parser.add_argument("--python", default=Path(getattr(sys, "_base_executable", sys.executable)), type=Path)
    parser.add_argument("--count", type=int, default=4096)
    parser.add_argument("--repetitions", type=int, default=5)
    parser.add_argument("--case", action="append", choices=CASES["SOURCES"])
    options = parser.parse_args()
    if options.count <= 0 or options.repetitions <= 0:
        parser.error("count and repetitions must be positive")
    options.output = options.output.resolve()
    options.output.mkdir(parents=True, exist_ok=False)
    env = toolchain_environment()
    result = {"python": subprocess.check_output([str(options.python), "--version"], text=True).strip(),
              "python_executable": str(options.python.resolve()),
              "rust": subprocess.check_output([str(RUSTC), TOOLCHAIN, "--version"], text=True).strip(),
              "platform": platform.platform(), "compiler_sha256": BASE["sha"](options.compiler),
              "before_sha256": BASE["sha"](options.before) if options.before else None,
              "count": options.count, "repetitions": options.repetitions, "cases": {}, "passed": False}
    path = options.output / "results.json"
    try:
        for case in options.case or CASES["SOURCES"]:
            print(f"measuring {case}", flush=True)
            row = measure(case, options, options.output / case, env)
            result["cases"][case] = row
            print(case, {name: round(record["median_ms"], 3) for name, record in row["timings"].items()}, flush=True)
            path.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        result["passed"] = True
    finally:
        path.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
