"""Exercise many live records and repeated shared-record creation on Linux."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
from textwrap import dedent

from benchmark import rss_probe
from memory_paths import CLASS, WRAPPER


PICK = dedent("""\
    def pick(value: int, flag: bool) -> Cell:
        first = Cell(value)
        second = Cell(value + 1)
        if flag:
            return first
        return second
    flag = int(input()) != 0
    """)

SHARED = dedent("""\
    def make(value: int) -> Cell:
        return Cell(value)
    def forward(value: Cell) -> Cell:
        return value
    old = make(-1)
    held = old
    for i in range(int(input())):
        current = forward(make(i))
        if current is old:
            print(-99)
        if i < 2:
            held = old
        old = current
    print(held.value)
    print(old.value)
    """)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--peak-rss", type=Path)
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    wrapper = folder / "stress-wrapper.c"
    wrapper.write_text(WRAPPER)
    cases = {}
    for n in (8, 32, 128):
        declarations = "".join(f"item{i} = pick({i}, flag)\n" for i in range(n))
        uses = "result = 0\n" + "".join(f"result += item{i}.value\n" for i in range(n))
        cases[f"{n}-live"] = (PICK + declarations + uses + "print(result)\n", "-O0", [
            ("1\n", 0, 0, f"{n * (n - 1) // 2}\n"),
            ("0\n", 0, 0, f"{n * (n + 1) // 2}\n"),
            ("1\n", 2 * n, 1, ""),
        ])
    cases["shared-long"] = (SHARED, "-O2", [
        ("1000000\n", 0, 0, "0\n999999\n"),
        ("1000000\n", 1000000, 1, ""),
    ])
    results = {}
    for name, (body, optimization, runs) in cases.items():
        source = folder / f"{name}.py"
        source.write_text(CLASS + body)
        elf = folder / name
        subprocess.run([options.compiler.resolve(), "build", source, optimization, "-o", elf], check=True)
        probe = folder / f"{name}-probe"
        subprocess.run(["cc", "-O2", "-no-pie", f"{elf}.o", wrapper, "-Wl,--wrap=malloc,--wrap=free", "-o", probe], check=True)
        rows = []
        for data, fail_at, status, output in runs:
            process = subprocess.run([probe], input=data, text=True, capture_output=True, check=False,
                                     env=dict(os.environ, PYR_TEST_FAIL_AT=str(fail_at)), timeout=30)
            assert (process.returncode, process.stdout) == (status, output), (name, process)
            if fail_at:
                assert "MemoryError" in process.stderr, (name, process.stderr)
            def metrics(key):
                return list(map(int, next(line for line in process.stderr.splitlines() if line.startswith(key)).split()[1:]))
            attempts, allocations, releases, live, peak, requested = metrics("memory ")
            usable_live, usable_peak, usable_total = metrics("usable ")
            assert allocations == releases and live == usable_live == 0, (name, process.stderr)
            assert usable_total >= requested, (name, process.stderr)
            if name == "shared-long":
                assert peak <= 5 and attempts == (fail_at or 1000001), (name, process.stderr)
            elif not fail_at:
                assert peak == n_for(name) + 1, (name, process.stderr)
            rows.append(dict(fail_at=fail_at, allocations=allocations, releases=releases, peak=peak,
                             requested=requested, usable_peak=usable_peak, usable_total=usable_total))
        ir = (folder / f"{name}.opt.ll").read_text()
        marked = re.sub(r"^(define .*) \{$", r"\1 sanitize_address {", ir, flags=re.MULTILINE)
        path = folder / f"{name}-asan"
        llvm, bitcode, obj = [Path(str(path) + suffix) for suffix in (".ll", ".bc", ".o")]
        llvm.write_text(marked)
        subprocess.run(["opt-19", "-passes=asan,verify", llvm, "-o", bitcode], check=True)
        subprocess.run(["llc-19", "-O0", "-filetype=obj", bitcode, "-o", obj], check=True)
        subprocess.run(["cc", "-O2", "-no-pie", "-fsanitize=address", obj, wrapper,
                        "-Wl,--wrap=malloc,--wrap=free", "-o", path], check=True)
        for data, fail_at, status, output in runs:
            check = subprocess.run([path], input=data, capture_output=True, text=True, timeout=30,
                                   env=dict(os.environ, ASAN_OPTIONS="abort_on_error=1:detect_leaks=1",
                                            PYR_TEST_FAIL_AT=str(fail_at)))
            assert (check.returncode, check.stdout) == (status, output) and "Sanitizer" not in check.stderr, (name, check)
        peak_rss = None
        if options.peak_rss:
            peak_rss = rss_probe(options.peak_rss.resolve(), [elf], int(runs[0][0]))["peak_rss_kib"]
        results[name] = dict(rows=rows, sanitizer_runs=len(runs), elf_bytes=elf.stat().st_size,
                             peak_rss_kib=peak_rss)
    (folder / "stress.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"{sum(row['sanitizer_runs'] for row in results.values())} stress cases passed with and without ASan/LSan")


def n_for(case):
    return int(case.split("-", 1)[0])


if __name__ == "__main__":
    main()
