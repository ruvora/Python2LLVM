"""Compare list operations with Rust controls using independently checked outputs."""

import argparse
import hashlib
from pathlib import Path
import statistics
import subprocess
from textwrap import dedent, indent

from benchmark import cpu_pin, rss_probe, run, save, summarize


WORKLOADS = {
    "fixed-update": ("", """
        xs = [1, 2, 3, 4]
        for i in range(n):
            j = i % 4
            xs[j] = xs[j] + (i % 23)
        return xs[1] + xs[3]
    """, """
        let mut xs = [1i64, 2, 3, 4];
        for i in 0..n { let j = (i % 4) as usize; xs[j] = add(xs[j], i % 23); }
        add(xs[1], xs[3])
    """),
    "strict-f64": ("", """
        xs: list[float] = [1.0, 2.0, 3.0, 4.0]
        for i in range(n):
            j = i % 4
            xs[j] = xs[j] * 0.75 + float(i % 97) * 0.5
        if xs[3] > 40.0:
            return n
        return -n
    """, """
        let mut xs = [1.0f64, 2.0, 3.0, 4.0];
        for i in 0..n { let j = (i % 4) as usize; xs[j] = xs[j] * 0.75 + (i % 97) as f64 * 0.5; }
        if xs[3] > 40.0 { n } else { n.checked_neg().unwrap() }
    """),
    "boolean": ("", """
        xs: list[bool] = [True, False, True, False]
        count = 0
        for i in range(n):
            j = i % 4
            if xs[j]:
                count += 1
            xs[j] = not xs[j]
        return count
    """, """
        let mut xs = [true, false, true, false];
        let mut count = 0;
        for i in 0..n { let j = (i % 4) as usize; if xs[j] { count = add(count, 1); } xs[j] = !xs[j]; }
        count
    """),
    "sequential-read": ("", """
        xs: list[int] = []
        for i in range(1024):
            xs.append(i % 13)
        total = 0
        for i in range(n):
            xs[0] = i % 23
            for value in xs:
                total += value
        return total
    """, """
        let mut xs: Vec<i64> = (0..1024).map(|i| i % 13).collect();
        let mut total = 0;
        for i in 0..n { xs[0] = i % 23; for value in &xs { total = add(total, *value); } }
        total
    """),
    "indexed-read": ("", """
        xs: list[int] = []
        for i in range(1024):
            xs.append(i % 101)
        total = 0
        state = n % 1024
        for i in range(n):
            state = (state * 1664525 + 1013904223) % 1024
            total += xs[state]
        return total
    """, """
        let xs: Vec<i64> = (0..1024).map(|i| i % 101).collect();
        let mut state = n % 1024;
        let mut total = 0;
        for _ in 0..n { state = add(mul(state, 1664525), 1013904223) % 1024; total = add(total, xs[state as usize]); }
        total
    """),
    "middle-pop": ("", """
        xs = [1, 2, 3, 4, 5, 6, 7, 8]
        total = 0
        for i in range(n):
            total += xs.pop(3)
            xs.append(i % 101)
        return total
    """, """
        let mut xs = vec![1, 2, 3, 4, 5, 6, 7, 8];
        let mut total = 0;
        for i in 0..n { total = add(total, xs.remove(3)); xs.push(i % 101); }
        total
    """),
    "tail-pop-and-shrink": ("", """
        xs: list[int] = [17]
        for i in range(n):
            xs.append(i % 101)
        total = 0
        for i in range(n):
            total += xs.pop()
        return total + xs[0]
    """, """
        let mut xs = vec![17i64];
        for i in 0..n { xs.push(i % 101); }
        let mut total = 0;
        for _ in 0..n { total = add(total, xs.pop().unwrap()); }
        add(total, xs[0])
    """),
    "slice": ("", """
        xs = [1, 2, 3, 4]
        total = 0
        for i in range(n):
            xs[0] = i % 101
            ys = xs[:3]
            ys[1] = i % 7
            total += ys[0] + ys[1] + xs[1]
        return total
    """, """
        let mut xs = [1i64, 2, 3, 4];
        let mut total = 0;
        for i in 0..n { xs[0] = i % 101; let mut ys = xs[..3].to_vec(); ys[1] = i % 7; total = add(total, add(add(ys[0], ys[1]), xs[1])); }
        total
    """),
    "shared-alias": ("""
        def update(a: list[int], b: list[int], n: int) -> int:
            a[1] = n
            return b[1]
    """, """
        a = [1, 2]
        alias = a
        total = 0
        for i in range(n):
            total += update(a, alias, i % 101)
        return total
    """, """
        let a = std::rc::Rc::new(std::cell::RefCell::new(vec![1i64, 2]));
        let alias = a.clone();
        let mut total = 0;
        for i in 0..n { a.borrow_mut()[1] = i % 101; total = add(total, alias.borrow()[1]); }
        total
    """),
    "function-return": ("""
        def make(value: int) -> list[int]:
            return [value, 17]
    """, """
        total = 0
        for i in range(n):
            xs = make(i % 101)
            total += xs[0] + xs[1]
        return total
    """, """
        fn make(value: i64) -> Vec<i64> { vec![value, 17] }
        let mut total = 0;
        for i in 0..n { let xs = make(i % 101); total = add(total, add(xs[0], xs[1])); }
        total
    """),
    "simultaneous-lists": ("", """
        a = [1]
        b = [2]
        c = [3]
        for i in range(n):
            a.append(i % 101)
            b.append(i % 103)
            c.append(i % 107)
        return len(a) + len(b) + len(c) + a[-1] + b[-1] + c[-1]
    """, """
        let (mut a, mut b, mut c) = (vec![1i64], vec![2i64], vec![3i64]);
        for i in 0..n { a.push(i % 101); b.push(i % 103); c.push(i % 107); }
        add(add(add(a.len() as i64, b.len() as i64), c.len() as i64), add(add(*a.last().unwrap(), *b.last().unwrap()), *c.last().unwrap()))
    """),
}

RUST = """\
fn add(a: i64, b: i64) -> i64 {{ a.checked_add(b).unwrap() }}
fn mul(a: i64, b: i64) -> i64 {{ a.checked_mul(b).unwrap() }}
fn work(n: i64) -> i64 {{
{body}
}}
fn main() {{
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    println!("{{}}", work(line.trim().parse().unwrap()));
}}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--case", choices=WORKLOADS)
    parser.add_argument("--verify-elf", type=Path, help="compare the generated native ELF with an earlier measurement")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    compiler = args.compiler.resolve()
    probe = folder / "peak-rss"
    subprocess.run(["cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", probe], check=True)
    result = dict(cpu=cpu_pin(), cases={}, compiler_sha256=hashlib.sha256(compiler.read_bytes()).hexdigest())
    for name, (definitions, python, rust) in WORKLOADS.items():
        if args.case and name != args.case:
            continue
        py, rs = folder / f"{name}.py", folder / f"{name}.rs"
        py.write_text(dedent(definitions) + "\ndef work(n: int) -> int:\n" + indent(dedent(python).strip(), "    ") + "\nprint(work(int(input())))\n")
        rs.write_text(RUST.format(body=indent(dedent(rust).strip(), "    ")))
        apps = {key: folder / f"{name}-{key}" for key in ("native", "rust")}
        source = py
        if args.verify_elf:
            source = args.verify_elf.resolve() / py.name
            assert source.read_bytes() == py.read_bytes(), "measurement used a different Python program"
        subprocess.run([compiler, "build", source, "-O2", "-o", apps["native"]], check=True)
        if args.verify_elf:
            measured = args.verify_elf.resolve() / apps["native"].name
            actual_hash = hashlib.sha256(apps["native"].read_bytes()).hexdigest()
            measured_hash = hashlib.sha256(measured.read_bytes()).hexdigest()
            result["cases"][name] = dict(measured_sha256=measured_hash, sha256=actual_hash,
                                         identical=actual_hash == measured_hash)
            save(folder / "results.json", result)
            print(name, "same ELF" if actual_hash == measured_hash else "different ELF", flush=True)
            continue
        subprocess.run(["rustc", "-Awarnings", "-O", rs, "-o", apps["rust"]], check=True)
        n = 10_000 if name == "sequential-read" else 1_000_000
        for _ in range(8):
            times = [run([app], n)["cpu_ns"] - run([app], 0)["cpu_ns"] for app in apps.values()]
            if min(times) >= 65_000_000 or max(times) >= 950_000_000:
                break
            if name == "simultaneous-lists" and n >= 4_000_000:
                break
            if name == "tail-pop-and-shrink" and n >= 16_000_000:
                break
            n *= 2
        samples, peaks = [], []
        for index in range(15):
            order = ("native", "rust") if index % 2 == 0 else ("rust", "native")
            pair = {key: [run([apps[key]], size) for size in (0, n)] for key in order}
            assert all(a["status"] == 0 and b["status"] == 0 and a["output"] == b["output"]
                       for a, b in zip(pair["native"], pair["rust"])), (name, pair)
            samples.append(pair)
            peaks.append({key: rss_probe(probe, [apps[key]], n) for key in order})
        times = {key: [pair[key][1]["cpu_ns"] - pair[key][0]["cpu_ns"] for pair in samples] for key in apps}
        rss = {key: [row[key]["peak_rss_kib"] for row in peaks] for key in apps}
        cpu = summarize([r / p for r, p in zip(times["rust"], times["native"])], .90, True)
        if min(times["native"] + times["rust"]) < 50_000_000:
            cpu["verdict"] = "MEASUREMENT_UNRESOLVED"
        memory = summarize([p / r for r, p in zip(rss["rust"], rss["native"])], 1.20, False)
        result["cases"][name] = dict(n=n, cpu=cpu, rss=memory, pairs=samples, peaks=peaks,
                                     cpu_median_ns={key: statistics.median(row) for key, row in times.items()},
                                     rss_median_kib={key: statistics.median(row) for key, row in rss.items()})
        save(folder / "results.json", result)
        print(name, cpu, memory, flush=True)


if __name__ == "__main__":
    main()
