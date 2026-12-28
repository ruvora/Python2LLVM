"""Reproducible Windows cross-runtime cold and persistent-request benchmarks."""
from __future__ import annotations

import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import platform
import queue
import statistics
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/benchmark-comparison"
RUNTIMES = ROOT / "target/toolchain/bench-runtimes"
TOOLCHAIN = "+nightly-2026-12-03-x86_64-pc-windows-gnu"
COUNTS = dict(loop=500000, list=500000, function=500000, string=50000,
              shared=50000, parallel=2000000, dict=300000, set=300000,
              recursion=29, matrix=80)
LABELS = {"loop": "정수 반복", "list": "리스트 생성·인덱싱", "function": "함수 호출",
          "string": "Unicode 문자열", "shared": "공유 리스트·2스레드",
          "parallel": "독립 계산·2스레드", "dict": "딕셔너리 빈도", "set": "집합 삽입·조회",
          "recursion": "재귀 Fibonacci", "matrix": "정수 행렬 곱"}


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest().upper()


def save(path, value):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def call(args, env=None, timeout=180, log=None):
    started = time.perf_counter()
    result = subprocess.run([str(x) for x in args], cwd=ROOT, env=env, capture_output=True,
                            text=True, encoding="utf-8", errors="replace", timeout=timeout)
    elapsed = time.perf_counter() - started
    if log:
        Path(log).write_text(result.stdout + result.stderr, encoding="utf-8")
    if result.returncode:
        raise RuntimeError(f"{args}\n{result.stdout}\n{result.stderr}")
    return result.stdout.strip(), elapsed


class MemoryCounters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
            "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage", "PrivateUsage")]


def peak_memory(process):
    counters = MemoryCounters()
    counters.cb = ctypes.sizeof(counters)
    api = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    api.argtypes = [wintypes.HANDLE, ctypes.POINTER(MemoryCounters), wintypes.DWORD]
    api.restype = wintypes.BOOL
    if not api(int(process._handle), ctypes.byref(counters), counters.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    return counters.PeakWorkingSetSize


def environment(native=False):
    env = os.environ.copy()
    for key in ("PYTHONHOME", "PYTHONPATH", "PYTHONSTARTUP", "PYTHONOPTIMIZE", "PYTHON_JIT", "PYPYLOG"):
        env.pop(key, None)
    env["PYTHONIOENCODING"] = "utf-8"
    env["RUSTPYTHONPATH"] = str(RUNTIMES / "rustpython-2026-12-07-lib/Lib")
    if native:
        env["PATH"] = ""
    return env


def engine_environment(engine):
    env = environment(engine["Native"])
    env.update(engine.get("Environment", {}))
    return env


def expected(name, n):
    if name == "loop":
        return n * (n - 1) * (2 * n - 1) // 6
    if name in ("list", "shared"):
        return n * (n - 1) // 2
    if name == "function":
        q, r = divmod(n, 97)
        return q * 14065 + 3 * r * (r - 1) // 2 + r
    if name == "string":
        return 6 * n
    if name == "parallel":
        period = 97 * 89
        q, r = divmod(n, period)
        return q * sum((i % 97) * (i % 89) for i in range(period)) + sum((i % 97) * (i % 89) for i in range(r))
    if name == "dict":
        q, r = divmod(n, 4096)
        return q * 4096 * 4097 // 2 + r * (r + 1) // 2
    if name == "set":
        q, r = divmod(n, 8192)
        m = min(n, 4096)
        return q * m + sum((i * 17) % 8192 < m for i in range(r))
    if name == "recursion":
        a, b = 0, 1
        for _ in range(n):
            a, b = b, a + b
        return a
    if name == "matrix":
        return sum(sum((3 * i + 5 * k) % 11 for i in range(n)) *
                   sum((7 * k + 2 * j) % 13 for j in range(n)) for k in range(n))
    raise KeyError(name)


def engines():
    result = []
    for version in ("3.12", "3.14", "3.15"):
        if version == "3.12":
            exe = RUNTIMES / "cpython-3.12.10/python.exe"
        else:
            exe, _ = call(["py", f"-{version}", "-c", "import sys; print(sys.executable)"])
            exe = Path(exe)
        result.append(dict(Id="cpython" + version.replace(".", ""), Label="CPython " + version,
                           Executable=str(exe), Native=False, Environment={"PYTHON_JIT": "0"}))
    latest = next(e for e in result if e["Id"] == "cpython315")
    result.append(dict(Id="cpython315-jit", Label="CPython 3.15 JIT", Executable=latest["Executable"], Native=False,
                       Environment={"PYTHON_JIT": "1"}))
    result.extend([
        dict(Id="pypy", Label="PyPy 8.1.1", Executable=str(RUNTIMES / "pypy3.12-v8.1.1-win64/pypy3.exe"), Native=False),
        dict(Id="rustpython", Label="RustPython bytecode", Executable=str(RUNTIMES / "rustpython.exe"), Native=False),
        dict(Id="rustpython-jit", Label="RustPython explicit JIT", Executable=str(RUNTIMES / "rustpython.exe"), Native=False),
        dict(Id="pyrustc", Label="pyrustc -O", Native=True),
        dict(Id="rust", Label="Rust -O checked", Native=True),
    ])
    for engine in result:
        if engine["Native"]:
            continue
        info = ('import sys,platform,json; j=getattr(sys,"_jit",None); '
                'print(json.dumps({"Version":sys.version,"Implementation":platform.python_implementation(),'
                '"GILEnabled":sys._is_gil_enabled() if hasattr(sys,"_is_gil_enabled") else None,'
                '"JITAvailable":j.is_available() if j and hasattr(j,"is_available") else None,'
                '"JITEnabled":j.is_enabled() if j and hasattr(j,"is_enabled") else None}))')
        output, _ = call([engine["Executable"], "-c", info], env=engine_environment(engine))
        engine["Info"] = json.loads(output)
        if engine["Id"] == "cpython315-jit" and not engine["Info"]["JITEnabled"]:
            raise RuntimeError("CPython 3.15 JIT was requested but is not enabled")
        engine["BinarySha256"] = sha(engine["Executable"])
    return result


def prepare_build():
    OUT.mkdir(parents=True, exist_ok=True)
    call([sys.executable, ROOT / "scripts/prepare-benchmark-suite.py"], log=OUT / "generation.log")
    manifest = json.loads((OUT / "generated/manifest.json").read_text(encoding="utf-8-sig"))
    _, compiler_seconds = call(["pwsh", "-NoProfile", "-File", ROOT / "scripts/cargo.ps1",
                               "build", "--release", "--locked", "-p", "pyrustc"],
                              timeout=900, log=OUT / "compiler-build.log")
    rustc = Path.home() / ".cargo/bin/rustc.exe"
    sysroot, _ = call([rustc, TOOLCHAIN, "--print", "sysroot"])
    bindir = Path(sysroot) / "lib/rustlib/x86_64-pc-windows-gnu/bin"
    env = os.environ.copy()
    env["PATH"] = os.pathsep.join([str(Path(sysroot) / "bin"), str(bindir), str(ROOT / "target/toolchain"), env["PATH"]])
    compiler = ROOT / "target/release/pyrustc.exe"
    build = dict(CompilerSha256=sha(compiler), CompilerPreparationSeconds=compiler_seconds,
                 RustVersion=call([rustc, TOOLCHAIN, "-vV"])[0], GeneratedManifest=manifest,
                 HarnessSha256=sha(__file__), Builds=[])
    for item in manifest["Workloads"]:
        for mode in ("Cold", "Warm"):
            for engine in ("pyrustc", "rust"):
                exe = OUT / "bin" / f"{item['Name']}-{engine}-{mode.lower()}.exe"
                exe.parent.mkdir(parents=True, exist_ok=True)
                if engine == "pyrustc":
                    args = [compiler, "build", item[mode + "Python"], "-O", "-o", exe]
                else:
                    args = [rustc, TOOLCHAIN, item[mode + "Rust"], "--edition=2024", "-O", "-C", "overflow-checks=yes",
                            "-Zunstable-options", "-Clinker-flavor=gnu-lld", "-Clink-self-contained=yes",
                            "-Clinker=" + str(bindir / "rust-lld.exe"), "-o", exe]
                _, elapsed = call(args, env=env, timeout=240, log=OUT / f"{item['Name']}-{engine}-{mode.lower()}-build.log")
                build["Builds"].append(dict(Workload=item["Name"], Engine=engine, Mode=mode,
                                            Executable=str(exe), Sha256=sha(exe), Seconds=elapsed,
                                            Command=[str(x) for x in args]))
                print(f"built {item['Name']} {engine} {mode} {elapsed:.3f}s", flush=True)
    if build["CompilerSha256"] != sha(compiler):
        raise RuntimeError("Compiler binary changed during preparation")
    save(OUT / "build.json", build)
    return build


def command(engine, item, mode):
    if engine["Native"]:
        if "Binaries" in engine:
            return [engine["Binaries"][item["Name"]][mode]]
        return [str(OUT / "bin" / f"{item['Name']}-{engine['Id']}-{mode.lower()}.exe")]
    key = ("RustPythonJit" if engine["Id"] == "rustpython-jit" else "") + mode + "Python"
    script = item[key]
    args = [engine["Executable"], "-u"]
    if item["Name"] in ("shared", "parallel"):
        args.append(str(ROOT / "benchmarks/cpython_runner.py"))
    return args + [script]


def cold(engine, item, count, timeout):
    started = time.perf_counter()
    process = subprocess.Popen(command(engine, item, "Cold"), cwd=ROOT, env=engine_environment(engine),
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        stdout, stderr = process.communicate(f"{count}\n".encode(), timeout=timeout)
        elapsed = time.perf_counter() - started
        memory = peak_memory(process)
        output = stdout.decode("utf-8").strip()
        error = stderr.decode("utf-8", errors="replace").strip()
        if process.returncode or error or output != str(expected(item["Name"], count)):
            raise RuntimeError(f"exit={process.returncode}; stdout={output}; stderr={error}")
        return dict(Seconds=elapsed, PeakWorkingSetBytes=memory, Result=output, ExitCode=process.returncode)
    finally:
        if process.poll() is None:
            process.kill()
            process.communicate()


class Persistent:
    def __init__(self, engine, item, timeout):
        self.timeout = timeout
        self.lines = queue.Queue()
        self.errors = []
        self.startup_started = time.perf_counter()
        self.process = subprocess.Popen(command(engine, item, "Warm"), cwd=ROOT,
                                        env=engine_environment(engine), stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=-1)
        def reader():
            for line in iter(self.process.stdout.readline, b""):
                self.lines.put(line.decode("utf-8", errors="replace").rstrip("\r\n"))
            self.lines.put(None)
        def errors():
            self.errors.append(self.process.stderr.read().decode("utf-8", errors="replace"))
        self.reader = threading.Thread(target=reader, daemon=True)
        self.err_reader = threading.Thread(target=errors, daemon=True)
        self.reader.start()
        self.err_reader.start()
        try:
            ready = self.read()
            if ready != "READY":
                raise RuntimeError(f"Expected READY, received {ready!r}")
            self.startup_seconds = time.perf_counter() - self.startup_started
        except Exception:
            self.close(force=True)
            raise

    def read(self):
        try:
            line = self.lines.get(timeout=self.timeout)
        except queue.Empty:
            raise TimeoutError("Persistent request exceeded deadline")
        if line is None:
            self.err_reader.join(timeout=2)
            raise RuntimeError("Process ended: " + "".join(self.errors))
        return line

    def request(self, count, result, batch=1):
        started = time.perf_counter()
        self.process.stdin.write((f"{count}\n" * batch).encode())
        self.process.stdin.flush()
        lines = [self.read() for _ in range(batch)]
        elapsed = time.perf_counter() - started
        if any(line != str(result) for line in lines):
            raise RuntimeError(f"Incorrect response: expected {result}, received {lines}")
        return dict(Seconds=elapsed / batch, BatchSeconds=elapsed, BatchSize=batch, Result=str(result))

    def close(self, force=False):
        if self.process.poll() is None:
            if force:
                self.process.kill()
            else:
                self.process.stdin.write(b"-1\n")
                self.process.stdin.flush()
                self.process.stdin.close()
            try:
                self.process.wait(timeout=self.timeout)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        memory = peak_memory(self.process)
        self.reader.join(timeout=2)
        self.err_reader.join(timeout=2)
        if not force and (self.process.returncode or "".join(self.errors).strip()):
            raise RuntimeError("Persistent shutdown failed: " + "".join(self.errors))
        return memory


def stats(runs):
    values = [x["Seconds"] * 1000 for x in runs]
    return dict(MedianMilliseconds=statistics.median(values), MinimumMilliseconds=min(values),
                MaximumMilliseconds=max(values), StandardDeviationMilliseconds=statistics.pstdev(values))


def memory_process(engine, item, n, oracle, options):
    """A fresh lifetime-peak sample with the same warmup and request protocol."""
    proc = Persistent(engine, item, options.timeout)
    sample = dict(PrimaryTimingProcess=False, WarmStartupSeconds=proc.startup_seconds,
                  WarmupRuns=[], WarmRuns=[], NoopRuns=[])
    completed = False
    try:
        total = 0.0
        while len(sample["WarmupRuns"]) < options.warmups or total < options.warmup_seconds:
            run = proc.request(n, oracle)
            sample["WarmupRuns"].append(run)
            total += run["BatchSeconds"]
        sample["WarmupSeconds"] = total
        sample["WarmupRequests"] = len(sample["WarmupRuns"])
        for _ in range(options.repetitions):
            sample["WarmRuns"].append(proc.request(n, oracle, options.batch))
            sample["NoopRuns"].append(proc.request(-2, 0, options.batch))
        completed = True
    finally:
        sample["PeakWorkingSetBytes"] = proc.close(force=not completed)
    return sample


def validate_build(build):
    for item in build["GeneratedManifest"]["Workloads"]:
        for field in ("OriginalPython", "OriginalRust", "ColdPython", "WarmPython", "ColdRust", "WarmRust",
                      "RustPythonJitColdPython", "RustPythonJitWarmPython"):
            if sha(item[field]) != item[field + "Sha256"]:
                raise RuntimeError(f"Source changed after build: {item[field]}")
    for binary in build["Builds"]:
        if sha(binary["Executable"]) != binary["Sha256"]:
            raise RuntimeError(f"Binary changed after build: {binary['Executable']}")
    if sha(ROOT / "target/release/pyrustc.exe") != build["CompilerSha256"]:
        raise RuntimeError("Compiler changed after suite build")


def validate_baseline(baseline, build):
    for binary in baseline["Binaries"]:
        if sha(binary["Executable"]) != binary["Sha256"]:
            raise RuntimeError(f"Preserved baseline binary changed: {binary['Executable']}")
    before = {item["Name"]: item for item in baseline["Sources"]["Workloads"]}
    for item in build["GeneratedManifest"]["Workloads"]:
        for field in ("OriginalPythonSha256", "OriginalRustSha256", "ColdPythonSha256", "WarmPythonSha256"):
            if item[field] != before[item["Name"]][field]:
                raise RuntimeError(f"Workload source differs from preserved baseline: {item['Name']} {field}")


def measure(build, options):
    validate_build(build)
    memory_repetitions = getattr(options, "memory_repetitions", 1)
    manifest = build["GeneratedManifest"]
    selected = engines()
    baseline = None
    if options.baseline_manifest:
        baseline = json.loads(Path(options.baseline_manifest).read_text(encoding="utf-8-sig"))
        validate_baseline(baseline, build)
        binaries = {}
        for binary in baseline["Binaries"]:
            binaries.setdefault(binary["Workload"], {})[binary["Mode"]] = binary["Executable"]
        selected.append(dict(Id="pyrustc-before", Label="pyrustc before optimization", Native=True,
                             Binaries=binaries, CompilerSha256=baseline["CompilerSha256"]))
    if options.engines:
        selected = [e for e in selected if e["Id"] in options.engines]
    report = dict(SchemaVersion=1, GeneratedAtUtc=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), HarnessSha256=sha(__file__),
                  Environment=dict(OS=platform.platform(), Machine=platform.machine(), LogicalProcessors=os.cpu_count()),
                  Protocol=dict(Cold="fresh process wall time, including startup/import/JIT/shutdown", Warm="persistent stdin request-to-checksum latency; IPC and formatting included",
                                MinimumWarmupRequests=options.warmups, MinimumWarmupSeconds=options.warmup_seconds,
                                Repetitions=options.repetitions, WarmBatchSize=options.batch,
                                WarmMemoryProcesses=memory_repetitions,
                                WarmMemory="median of independent process lifetime peaks; primary timing process plus fresh warmup/request processes",
                                Noop="count=-2 responds 0, no kernel; measured without subtraction"),
                  Engines=selected, Build=build, RuntimeProvenance=json.loads((ROOT / "benchmarks/runtime-provenance.json").read_text(encoding="utf-8-sig")), Workloads=[])
    if baseline is not None:
        report["Baseline"] = baseline
    processors, _ = call(["pwsh", "-NoProfile", "-Command", "Get-CimInstance Win32_Processor | Select-Object Name,NumberOfCores,NumberOfLogicalProcessors | ConvertTo-Json"])
    report["Environment"]["Processors"] = json.loads(processors)
    for wi, item in enumerate(manifest["Workloads"]):
        name = item["Name"]
        if options.workloads and name not in options.workloads:
            continue
        n = COUNTS[name]
        oracle = expected(name, n)
        print(f"BEGIN {name} count={n} oracle={oracle}", flush=True)
        result = dict(Name=name, Label=LABELS[name], Count=n, ExpectedResult=oracle,
                      Sources=item, EngineResults=[], ColdExecutionOrder=[], WarmExecutionOrder=[], MemoryExecutionOrder=[])
        report["Workloads"].append(result)
        records = {}
        for engine in selected:
            rec = dict(Engine=engine["Id"], Status="ok", ColdRuns=[], WarmRuns=[], WarmupRuns=[], NoopRuns=[])
            records[engine["Id"]] = rec
            result["EngineResults"].append(rec)
        # Rotate positions and alternate direction to balance before/after order.
        for iteration in range(options.repetitions):
            offset = (wi + iteration) % len(selected)
            order = selected[offset:] + selected[:offset]
            if (wi + iteration) % 2:
                order = order[::-1]
            for engine in order:
                rec = records[engine["Id"]]
                if rec["Status"] != "ok":
                    continue
                try:
                    run = cold(engine, item, n, options.timeout)
                    run["Iteration"] = iteration + 1
                    rec["ColdRuns"].append(run)
                    result["ColdExecutionOrder"].append(engine["Id"])
                except Exception as exc:
                    unsupported = engine["Id"] == "rustpython-jit" and ("JitError: function can't be jitted" in str(exc) or "Jit requires argument" in str(exc))
                    rec["Status"] = "unsupported" if unsupported else "failed"
                    rec["Error"] = str(exc)
                    print(f"{name} {engine['Id']} {rec['Status']}: {exc}", flush=True)
        live = {}
        warm_offset = wi % len(selected)
        warm_setup_order = selected[warm_offset:] + selected[:warm_offset]
        if wi % 2:
            warm_setup_order = warm_setup_order[::-1]
        try:
            for engine in warm_setup_order:
                rec = records[engine["Id"]]
                if rec["Status"] != "ok":
                    continue
                try:
                    proc = Persistent(engine, item, options.timeout)
                    live[engine["Id"]] = proc
                    rec["WarmStartupSeconds"] = proc.startup_seconds
                    total = 0.0
                    while len(rec["WarmupRuns"]) < options.warmups or total < options.warmup_seconds:
                        run = proc.request(n, oracle)
                        rec["WarmupRuns"].append(run)
                        total += run["BatchSeconds"]
                    rec["WarmupSeconds"] = total
                except Exception as exc:
                    rec["Status"] = "failed"
                    rec["Error"] = str(exc)
            for iteration in range(options.repetitions):
                offset = (wi + iteration) % len(selected)
                order = selected[offset:] + selected[:offset]
                if (wi + iteration) % 2:
                    order = order[::-1]
                for engine in order:
                    rec = records[engine["Id"]]
                    if rec["Status"] != "ok":
                        continue
                    proc = live[engine["Id"]]
                    try:
                        rec["WarmRuns"].append(proc.request(n, oracle, options.batch))
                        rec["NoopRuns"].append(proc.request(-2, 0, options.batch))
                        result["WarmExecutionOrder"].append(engine["Id"])
                    except Exception as exc:
                        rec["Status"] = "failed"
                        rec["Error"] = str(exc)
        finally:
            for eid, proc in live.items():
                records[eid]["WarmPeakWorkingSetBytes"] = proc.close(force=records[eid]["Status"] != "ok")
        for engine in warm_setup_order:
            rec = records[engine["Id"]]
            if rec["Status"] == "ok":
                rec["WarmMemoryRuns"] = [dict(PrimaryTimingProcess=True,
                    PeakWorkingSetBytes=rec["WarmPeakWorkingSetBytes"],
                    WarmupRequests=len(rec["WarmupRuns"]), WarmupSeconds=rec["WarmupSeconds"])]
                result["MemoryExecutionOrder"].append(dict(Process=1, Engine=engine["Id"]))
        for mi in range(1, memory_repetitions):
            offset = (wi + mi) % len(selected)
            order = selected[offset:] + selected[:offset]
            if (wi + mi) % 2:
                order = order[::-1]
            for engine in order:
                rec = records[engine["Id"]]
                if rec["Status"] != "ok":
                    continue
                try:
                    rec["WarmMemoryRuns"].append(memory_process(engine, item, n, oracle, options))
                    result["MemoryExecutionOrder"].append(dict(Process=mi + 1, Engine=engine["Id"]))
                except Exception as exc:
                    rec["Status"] = "failed"
                    rec["Error"] = str(exc)
                    print(f"{name} {engine['Id']} memory failed: {exc}", flush=True)
        for rec in records.values():
            if rec["Status"] == "ok":
                rec["Cold"] = stats(rec["ColdRuns"])
                rec["Warm"] = stats(rec["WarmRuns"])
                rec["Noop"] = stats(rec["NoopRuns"])
                rec["ColdPeakWorkingSetBytes"] = max(r["PeakWorkingSetBytes"] for r in rec["ColdRuns"])
                peaks = [r["PeakWorkingSetBytes"] for r in rec["WarmMemoryRuns"]]
                rec["WarmMemoryPeakMedianBytes"] = statistics.median(peaks)
                rec["WarmMemoryPeakMaximumBytes"] = max(peaks)
                print(f"{name} {rec['Engine']}: cold={rec['Cold']['MedianMilliseconds']:.3f}ms warm={rec['Warm']['MedianMilliseconds']:.3f}ms", flush=True)
        save(OUT / options.result, report)
    save(OUT / options.result, report)
    validate_build(build)
    if baseline is not None:
        validate_baseline(baseline, build)
    failures = [(w["Name"], r["Engine"], r.get("Error")) for w in report["Workloads"] for r in w["EngineResults"] if r["Status"] == "failed"]
    if failures:
        raise RuntimeError(f"Benchmark failures recorded: {failures}")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("build", "measure", "all"))
    parser.add_argument("--repetitions", type=int, default=7)
    parser.add_argument("--warmups", type=int, default=10)
    parser.add_argument("--warmup-seconds", type=float, default=2.0)
    parser.add_argument("--batch", type=int, default=3)
    parser.add_argument("--memory-repetitions", type=int, default=1,
                        help="Independent warm process lifetime peaks, including the primary timing process")
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--engines", nargs="*")
    parser.add_argument("--workloads", nargs="*")
    parser.add_argument("--result", default="results.json")
    parser.add_argument("--baseline-manifest", help="Optional preserved pyrustc binaries, measured in the same rotation")
    options = parser.parse_args()
    if options.memory_repetitions < 1:
        parser.error("--memory-repetitions must be at least one")
    if options.phase in ("build", "all"):
        build = prepare_build()
    else:
        build = json.loads((OUT / "build.json").read_text(encoding="utf-8-sig"))
    if options.phase in ("measure", "all"):
        measure(build, options)


if __name__ == "__main__":
    main()
