"""V159 audit probes. Product sources are read only."""

import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import runpy
from statistics import median
import subprocess
import sys
from time import perf_counter_ns


ROOT = Path(__file__).resolve().parents[1]
LANGUAGE = runpy.run_path(str(ROOT / "benchmarks/language_cases.py"))["SOURCES"]
TIMING = runpy.run_path(str(ROOT / "scripts/benchmark-native-regions.py"))
ENGINES = ("cpython", "compat", "mixed", "typed", "rust")
SUFFIX = ".exe" if os.name == "nt" else ""
PROFILES = ("compat", "mixed")
DRIVER = "\nimport sys\ncount: int = int(sys.argv[1])\nprint(checksum(count))\n"
TYPED_DRIVER = "\ncount: int = int(input())\nprint(checksum(count))\n"
RECORD = (ROOT / "benchmarks/native-record-projection.py").read_text().split("print(run(")[0]
RECORD = RECORD.replace("def run(count: int)", "def checksum(count: int)")
RECORD_FIELDS = (ROOT / "benchmarks/native-record-regions.py").read_text().split("def project(")[0]
RECORD_FIELDS += """
def checksum(count: int) -> int:
    row: Balance = Balance(7, 3)
    total: int = 0
    index: int
    for index in range(count):
        total += update(row, index % 7)
    return total + row.amount
"""
CASES = {
    "00-empty": (1, "pass\n", "", ""),
    "01-scalar": (200_000, """
def checksum(count: int) -> int:
    index: int = 0
    total: int = 0
    real: float = 0.0
    while index < count:
        total += index % 97
        real += 0.25
        index += 1
    return total + int(real)
""", "let mut f = 0.0f64; let mut t = 0; for i in 0..n { t += i % 97; f += 0.25; } t + f as i64", ""),
    "02-control": (200_000, """
def checksum(count: int) -> int:
    total: int = 0
    index: int
    for index in range(count):
        if index % 3 == 0:
            total += index % 97
        else:
            total -= index % 11
    return total
""", "let mut t = 0; for i in 0..n { if i % 3 == 0 { t += i % 97; } else { t -= i % 11; } } t", ""),
    "03-call": (200_000, LANGUAGE["calls"], "(0..n).map(contribution).sum()",
                "#[inline(never)] fn contribution(i: i64) -> i64 { (i % 97) * 3 + 1 }"),
    "04-list": (30_000, LANGUAGE["list-iteration"],
                "let mut v = Vec::new(); for i in 0..n { v.push(i % 97); } v.into_iter().sum()", ""),
    "05-record": (200_000, RECORD_FIELDS,
                  "let mut r = Item { quantity: 7, price: 3 }; let mut t = 0; for i in 0..n { t += adjust(&mut r, i % 7) + r.quantity; } t + r.quantity",
                  "struct Item { quantity: i64, price: i64 }\nfn adjust(r: &mut Item, i: i64) -> i64 { r.quantity += i; r.quantity * r.price }"),
    "06-fixed-map": (200_000, RECORD,
                     "let mut r = Item { quantity: 7, price: 3 }; let mut t = 0; for i in 0..n { let reply = respond(&mut r, i % 7); t += reply.cost + reply.available; } t + r.quantity",
                     "struct Item { quantity: i64, price: i64 }\nstruct Reply { cost: i64, available: i64 }\nfn respond(r: &mut Item, i: i64) -> Reply { r.quantity += i; Reply { cost: r.quantity * r.price, available: r.quantity } }"),
    "06-dynamic-map": (30_000, LANGUAGE["dictionary"],
                       "let mut m = std::collections::HashMap::from([(0,0),(1,0),(2,0),(3,0)]); let mut t = 0; for i in 0..n { let k = i % 4; let v = m[&k] + 1; m.insert(k,v); t += m[&k]; } t", ""),
    "07-closure": (30_000, "from typing import Callable\n" + LANGUAGE["closure"],
                   "let add = make_adder(7); (0..n).map(add).sum()",
                   "fn make_adder(offset: i64) -> impl Fn(i64) -> i64 { move |i| i % 97 + offset }"),
    "08-exception": (10_000, LANGUAGE["exceptions"],
                     "let mut t = 0; for i in 0..n { t += contribution(i).unwrap_or(1); } t",
                     "#[inline(never)] fn contribution(i: i64) -> Result<i64, &'static str> { if i % 2 == 1 { Err(\"odd\") } else { Ok(i % 97) } }"),
    "09-modules": (30_000, "from audit_helper import contribution\n\ndef checksum" + LANGUAGE["calls"].split("def checksum", 1)[1],
                   "(0..n).map(audit_helper::contribution).sum()", "mod audit_helper;"),
    "10-async": (10_000, LANGUAGE["async"], "drive(calculate(n))", """
async fn contribution(i: i64) -> i64 { i % 97 }
async fn calculate(n: i64) -> i64 {
    let mut t = 0;
    for i in 0..n { t += contribution(i).await; }
    t
}
fn drive<F: std::future::Future>(f: F) -> F::Output {
    let mut future = std::pin::pin!(f);
    match future.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(result) => result,
        std::task::Poll::Pending => panic!("the workload unexpectedly suspended"),
    }
}
"""),
}
INSPECT_CASES = ("00-empty", "03-call", "05-record", "06-fixed-map")


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def environment(engine, profile=False, ast_metrics=False):
    env = os.environ.copy()
    for key in ("PYRUSTC_SEMANTIC_IR", "PYRUSTC_EMIT_LANGUAGE_PROFILE", "PYRUSTC_TRACE_AST_SIZE"):
        env.pop(key, None)
    env.pop("PYRUSTC_REVIEW_RUST_AST", None)
    if engine == "compat":
        env["PYRUSTC_SEMANTIC_IR"] = "0"
    if profile:
        env["PYRUSTC_EMIT_LANGUAGE_PROFILE"] = "1"
    if ast_metrics:
        env["PYRUSTC_TRACE_AST_SIZE"] = "1"
    return env


def build_command(args, folder, engine, output, operation="build", emit=None):
    if engine == "rust":
        return [str(args.rustc), "--edition=2024", "-O", "-C", "overflow-checks=yes",
                str(folder / "reference.rs"), "-o", str(output), *([f"--emit={emit}"] if emit else [])]
    source = "typed.py" if engine == "typed" else "main.py"
    command = [str(args.compiler), operation, str(folder / source), "-O", "-o", str(output)]
    if engine in PROFILES:
        command.append("--compat-native")
    if emit:
        command.extend(("--emit", emit))
    return command


def run_build(command, log, env):
    start = perf_counter_ns()
    with log.open("w", encoding="utf-8") as result:
        completed = subprocess.run(command, stdout=result, stderr=subprocess.STDOUT, env=env, timeout=300)
    return {"status": "built" if not completed.returncode else "build-rejected",
            "exit": completed.returncode, "build_wall_ms": (perf_counter_ns() - start) / 1_000_000,
            "log": log.name, "command": command}


def materialize(folder, name, count, source, operation, declarations):
    folder.mkdir(parents=True, exist_ok=True)
    python = folder / "main.py"
    python.write_text(source + (DRIVER if name != "00-empty" else ""), encoding="utf-8")
    typed_python = folder / "typed.py"
    typed_python.write_text(source + (TYPED_DRIVER if name != "00-empty" else ""), encoding="utf-8")
    if name == "09-modules":
        (folder / "audit_helper.py").write_text("def contribution(value: int) -> int:\n    return (value % 97) * 3 + 1\n")
        (folder / "audit_helper.rs").write_text("#[inline(never)] pub fn contribution(i: i64) -> i64 { (i % 97) * 3 + 1 }\n")
    body = ("fn main() {}\n" if name == "00-empty" else f"""
{declarations}
fn checksum(n: i64) -> i64 {{ {operation} }}
fn main() {{
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let n = std::hint::black_box(input.trim().parse::<i64>().unwrap());
    println!("{{}}", std::hint::black_box(checksum(n)));
}}
""")
    (folder / "reference.rs").write_text(body, encoding="utf-8")
    return {"count": count, "python_ast_expressions": sum(isinstance(node, ast.expr) for node in ast.walk(ast.parse(python.read_text()))),
            "python_sha256": sha256(python), "typed_python_sha256": sha256(typed_python),
            "rust_sha256": sha256(folder / "reference.rs"), "engines": {}}


def binary(folder, engine, profile=False):
    return folder / (engine + ("-profile" if profile else "") + SUFFIX)


def run_sample(folder, engine, count, profile=False):
    command = ([sys.executable, "-I", "-B", str(folder / "main.py")] if engine == "cpython"
               else [str(binary(folder, engine, profile))])
    if engine in ("cpython", *PROFILES):
        command.append(str(count))
    if engine == "cpython" and folder.name == "09-modules":
        command.remove("-I")  # The local sibling is intentionally imported.
    cpu_start = TIMING["child_cpu_milliseconds"]() if os.name != "nt" else None
    start = perf_counter_ns()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, cwd=folder) as child:
        stdout, stderr = child.communicate(f"{count}\n", timeout=90)
        metrics = {"wall_ms": (perf_counter_ns() - start) / 1_000_000}
        if os.name == "nt":
            for key, metric in (("cpu_ms", "cpu_milliseconds"), ("cycles", "cpu_cycles"),
                                ("peak_working_set_kib", "peak_working_set_kib")):
                metrics[key] = TIMING[metric](child)
        else:
            metrics["cpu_ms"] = TIMING["child_cpu_milliseconds"]() - cpu_start
        return {"exit": child.returncode, "result": stdout.strip(), "stderr": stderr.strip(), **metrics}


def compare(folder, row, rounds):
    count = row["count"]
    values = (0, count, count + 17) if folder.name != "00-empty" else (0, count)
    expected = {str(n): run_sample(folder, "cpython", n)["result"] for n in values}
    if folder.name != "00-empty" and len(set(expected.values())) != len(values):
        raise ValueError(f"{folder.name} did not produce distinct checksums for {values}")
    row["expected"] = expected
    active = []
    for engine, result in row["engines"].items():
        if result["status"] != "built":
            continue
        verification = {str(n): run_sample(folder, engine, n) for n in values}
        result["verification"] = verification
        if not all(sample["exit"] == 0 and sample["result"] == expected[n] for n, sample in verification.items()):
            result["status"] = "execution-rejected-or-mismatch"
            continue
        result.update(status="verified", pairs=[])
        active.append(engine)
    for repeat in range(rounds):
        offset = repeat % len(active)
        for engine in active[offset:] + active[:offset]:
            order = (0, count) if repeat % 2 == 0 else (count, 0)
            samples = {str(n): run_sample(folder, engine, n) for n in order}
            if not all(sample["exit"] == 0 and sample["result"] == expected[n] for n, sample in samples.items()):
                raise ValueError(f"{folder.name}/{engine} drifted at round {repeat}")
            row["engines"][engine]["pairs"].append(samples)
    for engine in active:
        result = row["engines"][engine]
        pairs = result["pairs"]
        keys = set(pairs[0][str(count)]) - {"exit", "result", "stderr"}
        result["control_median"] = {k: median(pair["0"][k] for pair in pairs) for k in sorted(keys)}
        result["workload_median"] = {k: median(pair[str(count)][k] for pair in pairs) for k in sorted(keys)}
        result["paired_delta_median"] = {
            k: median(pair[str(count)][k] - pair["0"][k] for pair in pairs) for k in sorted(keys) if "peak" not in k
        }
        if engine in PROFILES and binary(folder, engine, True).is_file():
            profile = {}
            prefix = TIMING["PROFILE_PREFIX"]
            for n in (0, count):
                sample = run_sample(folder, engine, n, True)
                lines = [line[len(prefix):] for line in sample["stderr"].splitlines() if line.startswith(prefix)]
                if len(lines) == 1 and sample["exit"] == 0 and sample["result"] == expected[str(n)]:
                    profile[str(n)] = {k: int(v) for k, v in (field.split("=") for field in lines[0].split())}
            result["profile"] = profile
            if len(profile) == 2:
                result["profile_delta"] = {k: v - profile["0"][k] for k, v in profile[str(count)].items()}


def inspect_code(args, folder, row):
    for engine in ("compat", "mixed", "typed", "rust"):
        if row["engines"][engine]["status"] != "verified":
            continue
        outputs = ("llvm-ir", "asm") if engine == "rust" else ("mir", "llvm-ir")
        for emit in outputs:
            ext = {"llvm-ir": "ll", "mir": "mir", "asm": "s"}[emit]
            output = folder / f"{engine}.{ext}"
            log = folder / f"{engine}-{ext}.log"
            command = build_command(args, folder, engine, output, operation="inspect", emit=emit)
            env = environment(engine, ast_metrics=True)
            if ext == "mir" and args.pretty_rust:
                env["PYRUSTC_REVIEW_RUST_AST"] = str(folder / f"{engine}-generated.rs")
            artifact = run_build(command, log, env)
            if output.is_file():
                artifact["bytes"] = output.stat().st_size
            for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
                if line.startswith("pyrustc-ast-metrics "):
                    artifact["rust_ast"] = json.loads(line.split(" ", 1)[1])
            if ext == "mir" and output.is_file():
                contents = output.read_text(encoding="utf-8")
                artifact["mir_basic_blocks"] = len(re.findall(r"^\s+bb\d+: \{", contents, re.M))
            row["engines"][engine].setdefault("codegen", {})[ext] = artifact
        if args.objdump:
            for name, flags in (("disassembly", ("-d", "--demangle")), ("sections", ("-h",))):
                dump = folder / f"{engine}-{name}.txt"
                with dump.open("w", encoding="utf-8") as out:
                    subprocess.run([str(args.objdump), *flags, str(binary(folder, engine))], stdout=out, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("compiler", "rustc", "output", "objdump"):
        parser.add_argument(f"--{name}", type=lambda s: Path(s).resolve(), required=name != "objdump")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--case", choices=tuple(CASES), action="append")
    parser.add_argument("--pretty-rust", action="store_true", help="use the optional review-only compiler AST printer")
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--measure-only", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    results_file = args.output / "results.json"
    results = (json.loads(results_file.read_text()) if args.measure_only else {
        "platform": platform.platform(), "cpython": sys.version, "compiler_sha256": sha256(args.compiler),
        "rustc": subprocess.check_output([str(args.rustc), "--version", "-v"], text=True), "rounds": args.rounds, "cases": {},
    })
    for name in (args.case or CASES):
        case = CASES[name]
        print(name, flush=True)
        folder = args.output / name
        if args.measure_only:
            row = results["cases"][name]
            for result in row["engines"].values():
                if result["status"] in ("verified", "execution-rejected-or-mismatch"):
                    result["status"] = "built"
        else:
            row = materialize(folder, name, *case)
            results["cases"][name] = row
            for engine in ENGINES:
                if engine == "cpython":
                    row["engines"][engine] = {"status": "built"}
                    continue
                cmd = build_command(args, folder, engine, binary(folder, engine))
                result = run_build(cmd, folder / f"{engine}-build.log", environment(engine))
                row["engines"][engine] = result
                if result["status"] == "built":
                    result["binary_bytes"] = binary(folder, engine).stat().st_size
                if result["status"] == "built" and engine in PROFILES:
                    cmd = build_command(args, folder, engine, binary(folder, engine, True))
                    result["profile_build"] = run_build(cmd, folder / f"{engine}-profile-build.log", environment(engine, profile=True))
        if not args.build_only:
            compare(folder, row, args.rounds)
            if name in INSPECT_CASES and not args.measure_only:
                inspect_code(args, folder, row)
        results_file.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
