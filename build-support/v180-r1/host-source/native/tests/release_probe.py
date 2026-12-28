"""Controlled Linux experiments on the V160 release call-chain loop."""
import argparse
import csv
import ctypes as c
import os
from pathlib import Path
import random
import re
import statistics
import subprocess

from benchmark import cpu_pin, run, save


def command(*args):
    return subprocess.check_output(args, text=True, stderr=subprocess.STDOUT)


def build_variants(source, output):
    raw = source.read_text()
    loop = re.search(r"^([.\w]+):\n(?=\s*cmpq\s+%rax, %rsi\n\s*jge\s+([.\w]+)\n\s*addq\s+\$17, %rsi)", raw, re.M)
    if loop is None:
        raise ValueError("the original V160 assembly loop did not match")
    slow = re.compile(rf"(^{re.escape(loop[2])}:\n\s*addq\s+\$-19, %rsi\n)\s*jo\s+([.\w]+)\n", re.M)
    variants = {}
    for offset in (0, 16, 32, 48):
        for wide in (False, True):
            name = f"offset{offset}-{'long' if wide else 'short'}"
            text = raw[:loop.start()] + f"\t.p2align 6\n\t.fill {offset}, 1, 0x90\n" + raw[loop.start():]
            if wide:
                text, count = slow.subn(r"\1\t.byte 0x0f, 0x80\n\t.long \2 - . - 4\n", text)
                assert count == 1
            s = output / f"{name}.s"
            exe = output / name
            s.write_text(text)
            command("cc", "-pie", s, "-o", exe)
            disassembly = command("objdump", "-d", "--disassemble=main", exe)
            (output / f"{name}.objdump").write_text(disassembly)
            header = re.search(r"^\s*([0-9a-f]+):\s+48 39 c6\s+cmp\s+%rax,%rsi$", disassembly, re.M)
            assert header and int(header[1], 16) % 64 == offset, disassembly
            variants[name] = exe
    return variants


def measure(variants, n, repeats):
    rng = random.Random(160)
    expected = run([variants["rust"]], n)["output"]
    results = {name: [] for name in variants}
    names = list(variants)
    for _ in range(repeats):
        rng.shuffle(names)
        for name in names:
            row = run([variants[name]], n)
            assert (row["status"], row["output"]) == (0, expected), (name, row)
            results[name].append(row)
    return {name: {"cpu_median_ns": statistics.median(row["cpu_ns"] for row in rows), "samples": rows}
            for name, rows in results.items()}


def counters(binary, n, folder, name):
    groups = ["cycles,instructions,branches,branch-misses",
              "cycles,stalled-cycles-frontend,stalled-cycles-backend",
              "cycles,L1-icache-load-misses,iTLB-load-misses,L1-dcache-load-misses"]
    results = []
    for i, events in enumerate(groups):
        for repeat in range(3):
            path = folder / f"{name}-{i}-{repeat}.perf.csv"
            status = subprocess.run(["perf", "stat", "-x,", "-e", events, "-o", path, binary],
                                    input=f"{n}\n", text=True, capture_output=True, timeout=20)
            rows = list(csv.reader(path.read_text().splitlines())) if path.exists() else []
            results.append({"events": events, "status": status.returncode, "stderr": status.stderr, "csv": rows})
    return results


def llvm_emit(library, source, dest, optimize):
    """Use the same IR, target and codegen level for both LLVM builds."""
    llvm = c.CDLL(str(library))
    p, u, s = c.c_void_p, c.c_uint, c.c_char_p

    def bind(name, result, *arguments):
        func = getattr(llvm, name)
        func.restype = result
        func.argtypes = arguments
        return func

    for init in ("TargetInfo", "Target", "TargetMC", "AsmPrinter"):
        bind("LLVMInitializeX86" + init, None)()
    ctx = bind("LLVMContextCreate", p)()
    module, buffer, error, target = p(), p(), p(), p()
    triple = b"x86_64-unknown-linux-gnu"

    def check(failed):
        if failed:
            raise RuntimeError(c.string_at(error).decode() if error.value else "LLVM operation failed")

    check(bind("LLVMCreateMemoryBufferWithContentsOfFile", u, s, c.POINTER(p), c.POINTER(p))(
        os.fsencode(source), c.byref(buffer), c.byref(error)))
    check(bind("LLVMParseIRInContext", u, p, p, c.POINTER(p), c.POINTER(p))(
        ctx, buffer, c.byref(module), c.byref(error)))
    check(bind("LLVMVerifyModule", u, p, u, c.POINTER(p))(module, 2, c.byref(error)))
    check(bind("LLVMGetTargetFromTriple", u, s, c.POINTER(p), c.POINTER(p))(
        triple, c.byref(target), c.byref(error)))
    machine = bind("LLVMCreateTargetMachine", p, p, s, s, s, u, u, u)(target, triple, b"x86-64", b"", 2, 2, 0)
    assert machine
    if optimize:
        options = bind("LLVMCreatePassBuilderOptions", p)()
        problem = bind("LLVMRunPasses", p, p, s, p, p)(module, b"default<O2>", machine, options)
        if problem:
            raise RuntimeError(bind("LLVMGetErrorMessage", s, p)(problem).decode())
        bind("LLVMDisposePassBuilderOptions", None, p)(options)
    check(bind("LLVMVerifyModule", u, p, u, c.POINTER(p))(module, 2, c.byref(error)))
    for suffix, kind in ((".s", 0), (".o", 1)):
        check(bind("LLVMTargetMachineEmitToFile", u, p, p, s, u, c.POINTER(p))(
            machine, module, os.fsencode(str(dest) + suffix), kind, c.byref(error)))
    for name, handle in (("Module", module), ("TargetMachine", machine), ("Context", ctx)):
        dispose = "LLVMContextDispose" if name == "Context" else "LLVMDispose" + name
        bind(dispose, None, p)(handle)
    command("cc", "-pie", str(dest) + ".o", "-o", dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bench", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--llvm", type=Path)
    parser.add_argument("--llvm-unit", type=Path)
    parser.add_argument("--llvm-output", type=Path)
    parser.add_argument("--optimize", action="store_true")
    parser.add_argument("--core", type=int)
    args = parser.parse_args()
    bench, output = args.bench.resolve(), args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.llvm:
        llvm_emit(args.llvm, args.llvm_unit, args.llvm_output, args.optimize)
    elif args.prepare:
        build_variants(bench / "call-chain-v160.s", output)
    else:
        if args.core is None:
            core = cpu_pin()
        else:
            core = args.core
            os.sched_setaffinity(0, {core})
        modes = {"v160": bench / "call-chain-v160", "rust": bench / "call-chain-rust"}
        modes.update({entry.name: entry for entry in output.glob("offset*-*") if not entry.suffix})
        modes.update({entry.name: entry for entry in output.glob("llvm*-*") if not entry.suffix})
        samples = measure(modes, 160_000_000, 7)
        if args.core is None:
            for name in ("v160", "rust", "offset0-short", "offset32-long", "offset48-long"):
                if name in modes:
                    samples[name]["pmu"] = counters(modes[name], 160_000_000, output, name)
        save(output / f"probe-cpu{core}.json", samples)
        for name, result in samples.items():
            print(f"{name:18s} {result['cpu_median_ns'] / 1e6:8.2f} ms", flush=True)
