"""Paired comparison of native and Rust list growth, with source and raw samples."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess

from benchmark import cpu_pin, rss_probe, run, save, summarize


PYTHON = """\
def work(n: int) -> int:
    xs: list[int] = []
    for i in range(n):
        xs.append(i % 101)
    total = 0
    for value in xs:
        total += value
    return total

print(work(int(input())))
"""

RUST = """\
use std::io;
fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    let n: i64 = input.trim().parse().unwrap();
    let mut values = Vec::<i64>::new();
    for i in 0..n {
        if cfg!(matched_growth) && values.len() == values.capacity() {
            let current = values.capacity();
            let capacity = current.checked_add(current / 2).unwrap()
                .max(current.checked_add(1).unwrap()).max(4);
            values.try_reserve_exact(capacity - current).unwrap();
        }
        if values.len() == values.capacity() {
            values.try_reserve(1).unwrap();
        }
        values.push(i % 101);
    }
    let total = values.iter().fold(0i64, |sum, &x| sum.checked_add(x).unwrap());
    println!("{total}");
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--elements", type=int, default=8_000_000)
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    compiler = args.compiler.resolve()
    root = Path(__file__).resolve().parents[1]
    py, rs = folder / "growth.py", folder / "growth.rs"
    py.write_text(PYTHON)
    rs.write_text(RUST)
    variants = {name: folder / name for name in ("native", "native-double", "rust-vec", "rust-matched")}
    subprocess.run([compiler, "build", py, "-O2", "-o", variants["native"]], check=True)
    double = folder / "double-list.o"
    subprocess.run(["cc", "-O2", "-ffunction-sections", "-fPIC", "-DPYR_LIST_COMPARE_DOUBLE_GROWTH",
                    "-c", root / "src/backend/list_support.c", "-o", double], check=True)
    subprocess.run(["cc", f'{variants["native"]}.o', double, "-o", variants["native-double"]], check=True)
    for name, options in (("rust-vec", []), ("rust-matched", ["--cfg", "matched_growth"])):
        subprocess.run(["rustc", "-O", rs, "-o", variants[name], *options], check=True)
    probe = folder / "peak-rss"
    subprocess.run(["cc", "-O2", root / "tests/peak_rss.c", "-o", probe], check=True)
    size = args.elements
    pinned = cpu_pin()
    pairs, peaks = [], []
    engines = tuple(variants)
    for index in range(15):
        order = engines if index % 2 == 0 else engines[::-1]
        row = {name: [run([variants[name]], n) for n in (0, size)] for name in order}
        for scenario in (0, 1):
            expected = row["native"][scenario]["output"]
            assert all(values[scenario]["status"] == 0 and values[scenario]["output"] == expected
                       for values in row.values()), row
        pairs.append(row)
        peaks.append({name: rss_probe(probe, [variants[name]], size) for name in order})
    times = {name: [pair[name][1]["cpu_ns"] - pair[name][0]["cpu_ns"] for pair in pairs] for name in engines}
    memory = {name: [pair[name]["peak_rss_kib"] for pair in peaks] for name in engines}
    comparisons = {}
    for name in engines[1:]:
        cpu = summarize([r / p for r, p in zip(times[name], times["native"])], .90, True)
        rss = summarize([p / r for r, p in zip(memory[name], memory["native"])], 1.20, False)
        if min(times[name] + times["native"]) < 50_000_000:
            cpu["verdict"] = "MEASUREMENT_UNRESOLVED"
        comparisons[name] = {"cpu": cpu, "rss": rss}
    counts = {}
    for name, support in (("native", Path(f'{variants["native"]}.list.o')), ("native-double", double)):
        instrumented = folder / f"{name}-counted"
        subprocess.run(["cc", "-O2", f'{variants["native"]}.o', support,
                        root / "tests/list_allocator_trace.c", "-Wl,--wrap=malloc,--wrap=realloc,--wrap=free",
                        "-o", instrumented], check=True)
        counts[name] = {}
        for n in sorted({1_000, 100_000, 1_000_000, size}):
            observed = subprocess.run([instrumented], input=f"{n}\n", text=True, capture_output=True, check=True)
            row = json.loads(observed.stderr)
            assert row["live_at_exit"] == 0 and row["failed"] == 0, row
            counts[name][n] = row
    report = dict(cpu=pinned, elements=size, pairs=pairs, peaks=peaks, comparisons=comparisons, counts=counts,
                  compiler_sha256=hashlib.sha256(compiler.read_bytes()).hexdigest(),
                  cpu_median_ns={key: statistics.median(row) for key, row in times.items()},
                  rss_median_kib={key: statistics.median(row) for key, row in memory.items()})
    save(folder / "results.json", report)
    print(report["cpu_median_ns"], report["rss_median_kib"], comparisons)


if __name__ == "__main__":
    main()
