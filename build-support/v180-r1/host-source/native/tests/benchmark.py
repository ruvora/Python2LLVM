"""Build and measure the V160 release cases. Keep raw samples and ELF evidence."""
import argparse
import json
import os
from pathlib import Path
import random
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
import time


CASES = {
    "checked-int": ("", "x = 7\n    for i in range(n):\n        if x < i:\n            x += 17\n        else:\n            x -= 19\n    return x", "", "let mut x = 7; for i in 0..n { x = if x < i { add(x, 17) } else { sub(x, 19) }; } x"),
    "strict-float": ("", "x = 1.25\n    for i in range(n):\n        x = x * 0.75 + float(i % 97) * 0.5\n    if x > 41.0:\n        return n\n    return -n", "", "let mut x = 1.25; for i in 0..n { x = x * 0.75 + (i % 97) as f64 * 0.5; } if x > 41.0 { n } else { -n }"),
    "call-chain": ("def mix(x: int, i: int) -> int:\n    if x < i:\n        return x + 17\n    return x - 19\ndef hop(x: int, i: int) -> int:\n    return mix(x, i) - 1\n", "x = 7\n    for i in range(n):\n        x = hop(x, i)\n    return x", "fn mix(x: i64, i: i64) -> i64 { if x < i { add(x, 17) } else { sub(x, 19) } }\nfn hop(x: i64, i: i64) -> i64 { sub(mix(x, i), 1) }", "let mut x = 7; for i in 0..n { x = hop(x, i); } x"),
    "record-update": ("class Counter:\n    value: int\n    def __init__(self, value: int) -> None:\n        self.value = value\ndef update(a: Counter, i: int) -> None:\n    if a.value < i:\n        a.value += 17\n    else:\n        a.value -= 19\n", "counter = Counter(7)\n    for i in range(n):\n        update(counter, i)\n    return counter.value", "struct Counter { value: i64 }\nfn update(a: &mut Counter, i: i64) { a.value = if a.value < i { add(a.value, 17) } else { sub(a.value, 19) }; }", "let mut counter = Counter { value: 7 }; for i in 0..n { update(&mut counter, i); } counter.value"),
    "fixed-projection": ("", "x = 7\n    for i in range(n):\n        reply = {'cost': x, 'limit': i}\n        if reply['cost'] < reply['limit']:\n            x = reply['cost'] + 17\n        else:\n            x = reply['cost'] - 19\n    return x", "struct Reply { cost: i64, limit: i64 }", "let mut x = 7; for i in 0..n { let reply = Reply { cost: x, limit: i }; x = if reply.cost < reply.limit { add(reply.cost, 17) } else { sub(reply.cost, 19) }; } x"),
}

RUST_HEADER = '''use std::io::{self, Read};
#[cold]
fn fail(name: &str, site: usize) -> ! { eprintln!("{SOURCE}:{site}: {name}"); std::process::exit(1); }
fn add(a: i64, b: i64, site: usize) -> i64 { a.checked_add(b).unwrap_or_else(|| fail("NativeIntegerRange", site)) }
fn sub(a: i64, b: i64, site: usize) -> i64 { a.checked_sub(b).unwrap_or_else(|| fail("NativeIntegerRange", site)) }
fn neg(a: i64, site: usize) -> i64 { a.checked_neg().unwrap_or_else(|| fail("NativeIntegerRange", site)) }
fn input() -> i64 {
    let mut raw = Vec::new();
    let mut input = io::stdin().lock().bytes();
    let first = input.next().unwrap_or_else(|| fail("EOFError", INPUT_SITE));
    for byte in std::iter::once(first).chain(input) {
        let byte = byte.unwrap_or_else(|_| fail("NativeInputFormat", INPUT_SITE));
        if byte == b'\\n' { break; }
        raw.push(byte);
    }
    let digits = match raw.first() {
        Some(b'-' | b'+') => &raw[1..],
        _ => &raw[..],
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) { fail("NativeInputFormat", INPUT_SITE); }
    let number = std::str::from_utf8(&raw).unwrap_or_else(|_| fail("NativeInputFormat", INPUT_SITE));
    number.parse().unwrap_or_else(|_| fail("NativeIntegerRange", INPUT_SITE))
}
'''


def save(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def prepare(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for name, (helpers, body, rust_helpers, rust_body) in CASES.items():
        # V159's type backend requires declarations even for the loop target.
        body = ("i: int = 0\n    " + body).replace("x = 7", "x: int = 7").replace("x = 1.25", "x: float = 1.25")
        body = body.replace("counter = Counter(7)", "counter: Counter = Counter(7)")
        body = body.replace("reply = {", "reply: dict[str, int] = {")
        kernel = helpers + "def kernel(n: int) -> int:\n    " + body + "\n"
        source = folder / f"{name}.py"
        source.write_text(kernel + "print(kernel(int(input())))\n")
        (folder / f"{name}-argv.py").write_text("import sys\n" + kernel + "print(kernel(int(sys.argv[1])))\n")
        def line(*patterns):
            return next((n for n, statement in enumerate(kernel.splitlines(), 1)
                         if any(pattern in statement for pattern in patterns)), 0)
        locations = {"INPUT_SITE": len(kernel.splitlines()) + 1, "ADD_SITE": line("+= 17", "+ 17"),
                     "SUB_SITE": line("-= 19", "- 19"), "CALL_SITE": line("return mix(x, i) - 1"), "NEG_SITE": line("return -n")}
        rust = rust_helpers + "\nfn kernel(n: i64) -> i64 { " + rust_body + " }\nfn main() { println!(\"{}\", kernel(input())); }\n"
        rust = (rust.replace(", 17)", ", 17, ADD_SITE)").replace(", 19)", ", 19, SUB_SITE)")
                .replace("sub(mix(x, i), 1)", "sub(mix(x, i), 1, CALL_SITE)").replace("else { -n }", "else { neg(n, NEG_SITE) }"))
        constants = f"const SOURCE: &str = {json.dumps(str(source))};\n" + "".join(
            f"const {site}: usize = {number};\n" for site, number in locations.items())
        (folder / f"{name}.rs").write_text(RUST_HEADER + constants + rust)
    (folder / "empty.py").write_text("pass\n")
    (folder / "empty.rs").write_text("fn main() {}\n")


def build(folder, native, legacy, sources=None):
    sources = sources or folder
    evidence = {}
    for name in (*CASES, "empty"):
        if legacy:
            modes = ("compat", "mixed", "typed")
        else:
            modes = ("v160", "rust")
        for mode in modes:
            output = folder / f"{name}-{mode}"
            source = sources / f"{name}.py"
            environment = os.environ.copy()
            if mode in ("compat", "mixed", "typed"):
                command = [legacy, "build", source, "-O", "-o", output]
                if mode != "typed":
                    if name != "empty":
                        command[2] = sources / f"{name}-argv.py"
                    command.append("--compat-native")
                environment["PYRUSTC_SEMANTIC_IR"] = "0" if mode == "compat" else "1"
            elif mode == "rust":
                command = ["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes", "-Ctarget-cpu=x86-64",
                           "--emit", f"asm={output}.s,llvm-ir={output}.ll,link={output}", sources / f"{name}.rs"]
            else:
                command = [native, "build", source, "-O2", "-o", output]
                environment["PATH"] = "/usr/bin:/bin"
            output.unlink(missing_ok=True)
            start = time.perf_counter_ns()
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            process = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=180)
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            row = {"command": list(map(str, command)), "status": process.returncode,
                   "stderr": process.stderr, "stdout": process.stdout, "wall_ns": time.perf_counter_ns() - start,
                   "cpu_ns": round((after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime) * 1e9)}
            if process.returncode == 0:
                row["elf_bytes"] = output.stat().st_size
                row["sections"] = subprocess.check_output(["size", "-A", output], text=True)
                row["needed"] = subprocess.check_output(["readelf", "-d", output], text=True)
                if mode == "v160":
                    meta = json.loads(Path(f"{output}.json").read_text())
                    assert meta["runtime_services"] == [], name
                    assert "pyr_v1_" not in subprocess.check_output(["nm", output], text=True), name
            evidence[f"{name}/{mode}"] = row
            save(folder / ("build-v159.json" if legacy else "build.json"), evidence)
            print(name, mode, process.returncode, flush=True)
            if mode in ("v160", "rust") and process.returncode:
                raise RuntimeError(row)


def run(command, n, *, split_cpu=False):
    # posix_spawn avoids charging a fork of the benchmark harness to peak RSS.
    with tempfile.TemporaryFile() as source, tempfile.TemporaryFile() as output:
        source.write(f"{n}\n".encode())
        source.seek(0)
        argv = list(map(str, command))
        start = time.perf_counter_ns()
        pid = os.posix_spawn(argv[0], argv, os.environ,
                             file_actions=[(os.POSIX_SPAWN_DUP2, source.fileno(), 0),
                                           (os.POSIX_SPAWN_DUP2, output.fileno(), 1),
                                           (os.POSIX_SPAWN_DUP2, output.fileno(), 2)])
        _, status, usage = os.wait4(pid, 0)
        wall_ns = time.perf_counter_ns() - start
        output.seek(0)
        data = output.read().decode(errors="replace")
        result = {"status": os.waitstatus_to_exitcode(status), "output": data,
                  "wall_ns": wall_ns, "cpu_ns": round((usage.ru_utime + usage.ru_stime) * 1e9)}
        if split_cpu:
            result.update(user_ns=round(usage.ru_utime * 1e9), system_ns=round(usage.ru_stime * 1e9))
        return result


def cpu_pin():
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    return cpu


def summarize(values, threshold, higher):
    rng = random.Random(160)
    bootstrap = sorted(statistics.median(rng.choices(values, k=len(values))) for _ in range(4000))
    low, high = bootstrap[100], bootstrap[3899]
    if (higher and low >= threshold) or (not higher and high <= threshold):
        verdict = "PASS"
    elif (higher and high < threshold) or (not higher and low > threshold):
        verdict = "PERFORMANCE_FAIL"
    else:
        verdict = "MEASUREMENT_UNRESOLVED"
    return {"median": statistics.median(values), "ci95": [low, high], "verdict": verdict}


def pmu(folder, name, mode, n):
    perf = shutil.which("perf")
    if not perf:
        return {"status": "perf unavailable in this container"}
    output = folder / f"{name}-{mode}.perf.csv"
    command = [perf, "stat", "-e", "cycles,instructions,branches,branch-misses", "-x,", "-o", output,
               folder / f"{name}-{mode}"]
    p = subprocess.run(command, input=f"{n}\n", capture_output=True, text=True, timeout=25)
    return {"status": p.returncode, "stderr": p.stderr, "output": output.read_text() if output.exists() else ""}


def rss_probe(probe, command, n, *, timeout=25):
    output = subprocess.run([probe, *command], input=f"{n}\n", capture_output=True, text=True, timeout=timeout)
    if output.returncode:
        raise RuntimeError(f"RSS probe failed ({output.returncode}): {output.stderr}")
    peak, rss, pss = map(int, output.stderr.split())
    return {"hwm_kib": peak, "rss_at_exit_kib": rss, "pss_at_exit_kib": pss,
            "peak_rss_kib": max(peak, rss), "output": output.stdout}


def gate(folder, samples, start_size):
    results = {"cpu": cpu_pin(), "samples_per_case": samples, "cases": {}}
    engines = ("rust", "v160")
    probe = folder / "peak-rss"
    if not probe.is_file():
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", Path(__file__).with_name("peak_rss.c"), "-o", probe], check=True)
    for name in (*CASES, "empty"):
        commands = {mode: [folder / f"{name}-{mode}"] for mode in engines}
        if name != "empty":
            failures = [(b"", "EOFError"), (b"\n", "NativeInputFormat"), (b"9223372036854775808\n", "NativeIntegerRange")]
            if name == "strict-float":
                failures.append((b"-9223372036854775808\n", "NativeIntegerRange"))
            for raw, expected in failures:
                errors = []
                for command in commands.values():
                    result = subprocess.run(command, input=raw, capture_output=True, timeout=10)
                    assert result.returncode == 1 and result.stdout == b"" and expected.encode() in result.stderr, result
                    errors.append(result.stderr)
                assert errors[0] == errors[1], errors
        n = start_size if name != "empty" else 0
        calibrated = name == "empty"
        while n:
            cpu = {mode: run(commands[mode], n)["cpu_ns"] - run(commands[mode], 0)["cpu_ns"] for mode in engines}
            if min(cpu.values()) >= 60_000_000:
                calibrated = True
                break
            if n >= 250_000_000:
                break
            n = min(n * 2, 250_000_000)
        pairs = []
        for index in range(samples):
            order = engines if index % 2 == 0 else engines[::-1]
            rows = {}
            for mode in order:
                rows[mode] = {"baseline": run(commands[mode], 0), "sample": run(commands[mode], n)}
            for scenario in ("baseline", "sample"):
                assert all(rows[mode][scenario]["status"] == 0 for mode in engines), rows
                assert rows["v160"][scenario]["output"] == rows["rust"][scenario]["output"], rows
            pairs.append(rows)
        report = {"iterations": n, "pairs": pairs}
        if name != "empty":
            kernel = {mode: [pair[mode]["sample"]["cpu_ns"] - pair[mode]["baseline"]["cpu_ns"] for pair in pairs] for mode in engines}
            report["kernel_median_ns"] = {mode: statistics.median(kernel[mode]) for mode in engines}
            report["cpu_efficiency"] = summarize([control / experimental for control, experimental in zip(kernel["rust"], kernel["v160"])], 0.80, True)
            if not calibrated or min(min(values) for values in kernel.values()) < 50_000_000:
                report["cpu_efficiency"]["verdict"] = "MEASUREMENT_UNRESOLVED"
        if name in ("empty", "record-update", "fixed-projection"):
            rss = []
            for index in range(samples):
                order = engines if index % 2 == 0 else engines[::-1]
                rows = {mode: rss_probe(probe, commands[mode], n) for mode in order}
                assert rows["v160"]["output"] == rows["rust"]["output"]
                rss.append(rows)
            report["rss_source"] = "/proc VmHWM and smaps_rollup at PTRACE_EVENT_EXIT after exec"
            report["rss_pairs"] = rss
            report["rss_ratio"] = summarize([row["v160"]["peak_rss_kib"] / row["rust"]["peak_rss_kib"] for row in rss], 1.50, False)
            report["rss_median_kib"] = {mode: statistics.median(row[mode]["peak_rss_kib"] for row in rss) for mode in engines}
        report["pmu"] = {mode: pmu(folder, name, mode, n) for mode in engines}
        results["cases"][name] = report
        save(folder / "gate.json", results)
        print(name, n, report.get("cpu_efficiency"), report.get("rss_ratio"), flush=True)


def cross(folder, modes, n, probe):
    cpu = cpu_pin()
    results = []
    for name in (*CASES, "empty"):
        for mode in modes:
            output = folder / f"{name}-{mode}"
            if mode == "cpython":
                command = [sys.executable, "-I", "-B", folder / f"{name}.py"]
            elif output.exists():
                command = [output] + ([str(n)] if mode in ("compat", "mixed") and name != "empty" else [])
            else:
                results.append({"case": name, "mode": mode, "status": "build failed"})
                continue
            rows = [run(command, n) for _ in range(7)]
            row = {"case": name, "mode": mode, "samples": rows,
                   "median_cpu_ns": statistics.median(r["cpu_ns"] for r in rows)}
            if probe and all(sample["status"] == 0 for sample in rows):
                memory = [rss_probe(probe, command, n) for _ in range(7)]
                assert all(sample["output"] == rows[0]["output"] for sample in memory)
                row["memory_samples"] = memory
                row["median_rss_kib"] = statistics.median(sample["peak_rss_kib"] for sample in memory)
            results.append(row)
    save(folder / f"cross-{modes[0]}.json", {"cpu": cpu, "iterations": n, "results": results})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "build", "gate", "cross"])
    parser.add_argument("folder", type=Path)
    parser.add_argument("--native", type=Path)
    parser.add_argument("--legacy", type=Path)
    parser.add_argument("--samples", type=int, default=15)
    parser.add_argument("--sources", type=Path)
    parser.add_argument("--size", type=int)
    parser.add_argument("--peak-rss", type=Path)
    parser.add_argument("--modes", nargs="+", default=["cpython"])
    args = parser.parse_args()
    folder = args.folder.resolve()
    if args.action == "prepare": prepare(folder)
    if args.action == "build":
        build(folder, args.native.resolve() if args.native else None, args.legacy,
              args.sources.resolve() if args.sources else None)
    if args.action == "gate": gate(folder, args.samples, args.size or 10_000_000)
    if args.action == "cross": cross(folder, args.modes, args.size or 20_000, args.peak_rss.resolve() if args.peak_rss else None)
