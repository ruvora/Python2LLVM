"""Compare native record storage with matching Rust storage and Python outputs."""
import argparse
import os
import statistics
import subprocess
from pathlib import Path
from textwrap import dedent

from benchmark import cpu_pin, rss_probe, run, save, summarize
from memory_paths import CLASS, WRAPPER


INPUT = "count = int(input())\ntotal = 0\n"
MAKE = "def make(value: int) -> Cell:\n    return Cell(value)\n"
PICK = dedent("""\
    def pick(value: int, flag: bool) -> Cell:
        a = Cell(value)
        b = Cell(value)
        if flag:
            return a
        return b
    """)
RUST = dedent("""\
    #![feature(allocator_api)]
    use std::alloc::{Layout, System};
    use std::cell::Cell as Mutable;
    use std::io::{self, BufRead};
    use std::rc::Rc;
    #[global_allocator]
    static ALLOCATOR: System = System;
    struct Cell { value: i64 }
    fn make(value: i64) -> Cell { Cell { value } }
    unsafe extern "C" {
        fn pyr_bench_malloc(size: usize) -> *mut Cell;
    }
    fn new_owned(value: i64) -> Result<Box<Cell>, &'static str> {
        let address = unsafe { pyr_bench_malloc(Layout::new::<Cell>().size()) };
        if address.is_null() { return Err("MemoryError") }
        unsafe { address.write(make(value)); Ok(Box::from_raw(address)) }
    }
    fn pick(value: i64, flag: bool) -> Result<Box<Cell>, &'static str> {
        let a = new_owned(value)?;
        let b = new_owned(value)?;
        Ok(if flag { a } else { b })
    }
    fn add(a: i64, b: i64) -> Result<i64, &'static str> {
        a.checked_add(b).ok_or("NativeIntegerRange")
    }
    fn main() {
        let line = io::stdin().lock().lines().next().expect("EOFError").unwrap();
        let count: i64 = line.trim().parse().expect("NativeInputFormat");
        match compute(count) {
            Ok(total) => println!("{total}"),
            Err(kind) => { eprintln!("{kind}"); std::process::exit(1) },
        }
    }
    fn compute(count: i64) -> Result<i64, &'static str> {
        let mut total = 0;
    """)

ACCUMULATE = "    current.value += 1\n    total += current.value\n"
ACCUMULATE_RUST = "current.value = add(current.value, 1)?; total = add(total, current.value)?;"
CASES = {
    "stack": (INPUT + "for i in range(count):\n    current = Cell(i)\n" + ACCUMULATE,
              f"for i in 0..count {{ let mut current = Cell {{ value: i }}; {ACCUMULATE_RUST} }}", False),
    "caller-slot": (MAKE + INPUT + "for i in range(count):\n    current = make(i)\n" + ACCUMULATE,
                    f"for i in 0..count {{ let mut current = make(i); {ACCUMULATE_RUST} }}", False),
    "owned": (PICK + INPUT + "for i in range(count):\n    current = pick(i, i < 2)\n" + ACCUMULATE,
              f"for i in 0..count {{ let mut current = pick(i, i < 2)?; {ACCUMULATE_RUST} }}", True),
    "shared": (MAKE + INPUT + dedent("""\
        old = make(-1)
        alias = old
        for i in range(count):
            current = make(i)
            if alias is current:
                total += 1
            total += old.value
            alias = old
            old = current
        total += alias.value
        """), """
        let mut old = Rc::try_new(Mutable::new(-1)).map_err(|_| "MemoryError")?;
        let mut alias = Rc::clone(&old);
        for i in 0..count {
            let current = Rc::try_new(Mutable::new(i)).map_err(|_| "MemoryError")?;
            if Rc::ptr_eq(&alias, &current) { total = add(total, 1)?; }
            total = add(total, old.get())?;
            alias = Rc::clone(&old);
            old = current;
        }
        total = add(total, alias.get())?;
        """, True),
    "two-live": (PICK + INPUT + dedent("""\
        for i in range(count):
            first = pick(i, i < 2)
            second = pick(i, i < 2)
            if first is second:
                total += 1
            total += first.value
            total += second.value
        """), """
        for i in 0..count {
            let first = pick(i, i < 2)?;
            let second = pick(i, i < 2)?;
            if std::ptr::eq(&*first, &*second) { total = add(total, 1)?; }
            total = add(total, first.value)?;
            total = add(total, second.value)?;
        }
        """, True),
}


def allocator_counts(folder, name, binary):
    sample = folder / f"{name}-allocated"
    wrapper = folder / "allocator.c"
    wrapper.write_text(WRAPPER + '\nvoid *pyr_bench_malloc(size_t) __attribute__((alias("__wrap_malloc")));\n')
    native = binary.name.endswith("-pyrustc")
    source = Path(f"{binary}.o") if native else folder / f"{name}.rs"
    if native:
        command = ["cc", "-no-pie", source, wrapper, "-Wl,--wrap=malloc,--wrap=free", "-o", sample]
    else:
        wrapper_object = folder / "allocator.o"
        subprocess.run(["cc", "-c", wrapper, "-o", wrapper_object], check=True)
        command = ["rustc", "-Awarnings", "-O", "--crate-name", "record_trace", source,
                   "-C", f"link-arg={wrapper_object}", "-C", "link-arg=-Wl,--wrap=malloc,--wrap=free", "-o", sample]
    subprocess.run(command, check=True, env=dict(os.environ, RUSTC_BOOTSTRAP="record_trace"))
    def collect(n):
        output = subprocess.run([sample.resolve()], input=f"{n}\n", text=True, capture_output=True, check=True)
        counters = next(line for line in output.stderr.splitlines() if line.startswith("memory "))
        return list(map(int, counters.split()[1:]))
    return {"empty": collect(0), "iterations_128": collect(128)}


def link_allocator(folder, binaries):
    source = folder / "allocator-barrier.c"
    source.write_text(dedent("""\
        #include <stdlib.h>
        void *__real_malloc(size_t);
        void *pyr_bench_malloc(size_t size) { return __real_malloc(size); }
        void *__wrap_malloc(size_t) __attribute__((alias("pyr_bench_malloc")));
        """))
    obj = folder / "allocator-barrier.o"
    subprocess.run(["cc", "-O2", "-c", source, "-o", obj], check=True)
    native = binaries["pyrustc"]
    subprocess.run(["cc", "-no-pie", f"{native}.o", obj, "-Wl,--wrap=malloc", "-o", native], check=True)
    return ["-C", f"link-arg={obj}", "-C", "link-arg=-Wl,--wrap=malloc"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("peak_rss", type=Path)
    parser.add_argument("--previous", type=Path, help="directory of approved preceding release object executables")
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    result = {"cpu": cpu_pin(), "cases": {}}
    for name, (body, rust, expected_heap) in CASES.items():
        py, rs = folder / f"{name}.py", folder / f"{name}.rs"
        py.write_text(CLASS + body + "print(total)\n")
        rs.write_text(RUST + rust + '\nOk(total)\n}\n')
        binaries = {engine: folder / f"{name}-{engine}" for engine in ("pyrustc", "rust")}
        subprocess.run([options.compiler.resolve(), "build", py, "-O2", "-o", binaries["pyrustc"]], check=True)
        allocator = link_allocator(folder, binaries) if expected_heap else []
        subprocess.run(["rustc", "-Awarnings", "-O", "--crate-name", "record_benchmark", rs, "-o", binaries["rust"], *allocator],
                       check=True, env=dict(os.environ, RUSTC_BOOTSTRAP="record_benchmark"))
        counts = {engine: allocator_counts(folder, name, binary) for engine, binary in binaries.items()}
        allocates = {engine: row["iterations_128"][1] > row["empty"][1] for engine, row in counts.items()}
        cases_match = all(observed == expected_heap for observed in allocates.values())
        commands = {engine: [path] for engine, path in binaries.items()}
        if options.previous:
            commands["previous"] = [options.previous.resolve() / f"{name}-pyrustc"]
        n = 20_000_000 if not expected_heap else 2_000_000
        while cases_match and n < 400_000_000:
            measured = [run(command, n)["cpu_ns"] - run(command, 0)["cpu_ns"] for command in commands.values()]
            if min(measured) >= 60_000_000 or max(measured) >= 300_000_000:
                break
            n = min(n * 2, 400_000_000)
        pairs, peaks = [], []
        for index in range(15):
            engines = tuple(commands) if index % 2 == 0 else tuple(reversed(commands))
            current = {engine: [run(commands[engine], count) for count in (0, n)] for engine in engines}
            for pyr, rust_row in zip(current["pyrustc"], current["rust"]):
                assert (pyr["status"], pyr["output"]) == (0, rust_row["output"]), current
            if options.previous:
                for old, new in zip(current["previous"], current["pyrustc"]):
                    assert (old["status"], old["output"]) == (0, new["output"]), current
            pairs.append(current)
            peaks.append({engine: rss_probe(options.peak_rss.resolve(), commands[engine], n) for engine in engines})
        times = {engine: [pair[engine][1]["cpu_ns"] - pair[engine][0]["cpu_ns"] for pair in pairs] for engine in commands}
        memory = {engine: [pair[engine]["peak_rss_kib"] for pair in peaks] for engine in commands}
        cpu = summarize([r / p for r, p in zip(times["rust"], times["pyrustc"])], 0.90, True)
        rss = summarize([p / r for r, p in zip(memory["rust"], memory["pyrustc"])], 1.20, False)
        if not cases_match or min(min(values) for values in times.values()) < 50_000_000:
            cpu["verdict"] = "MEASUREMENT_UNRESOLVED"
        if not cases_match:
            rss["verdict"] = "MEASUREMENT_UNRESOLVED"
        result["cases"][name] = dict(iterations=n, cpu=cpu, rss=rss, allocates=allocates,
                                    counts=counts, cpu_ns={k: statistics.median(v) for k, v in times.items()},
                                    rss_kib={k: statistics.median(v) for k, v in memory.items()},
                                    cpu_pairs=pairs, rss_pairs=peaks)
        if options.previous:
            result["cases"][name]["regression_cpu"] = summarize([n / o for n, o in zip(times["pyrustc"], times["previous"])], 1.05, False)
            result["cases"][name]["regression_rss"] = summarize([n / o for n, o in zip(memory["pyrustc"], memory["previous"])], 1.10, False)
        save(folder / "memory-benchmark.json", result)
        print(name, cpu, rss, allocates, flush=True)


if __name__ == "__main__":
    main()
