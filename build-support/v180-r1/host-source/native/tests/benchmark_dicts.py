"""Measure ordered dictionaries against a pinned IndexMap and matched native layout."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
from textwrap import indent

from benchmark import cpu_pin, rss_probe, run, save, summarize


CASES = {
    "fixed-read": (400_000_000, """d = {1: 5, 2: 11}
s = 0
for i in range(n):
    if s < i:
        s += d[1]
    else:
        s += d[2]
return s""", """let d = [5, 11];
let mut s = 0;
for i in 0..n { s += if s < i { d[0] } else { d[1] }; }
s"""),
    "fixed-update": (400_000_000, """d = {1: 7, 2: 89}
for i in range(n):
    if d[1] < i:
        d[1] = d[1] + 17
    else:
        d[1] = d[1] - 19
return d[1]""", """let mut d = [7, 89];
for i in 0..n { d[0] = if d[0] < i { d[0] + 17 } else { d[0] - 19 }; }
d[0]"""),
    "insert": (1_000_000, """d: dict[int, int] = {}
for i in range(n):
    d[i] = i
return len(d)""", """let mut d = Map::new();
for i in 0..n { d.put(i, i); }
d.len()"""),
    "lookup-hit-miss": (10_000_000, """d: dict[int, int] = {}
for i in range(1024):
    d[i] = i * 2
s = 0
for i in range(n):
    key = i % 2048
    if key in d:
        s += d[key]
return s""", """let mut d = Map::new();
for i in 0..1024 { d.put(i, i * 2); }
let mut s = 0;
for i in 0..n { let k = i % 2048; if d.has(k) { s += d.get(k); } }
s"""),
    "random-read": (8_000_000, """d: dict[int, int] = {}
for i in range(32768):
    d[i] = i * 3
s = 0
for i in range(n):
    s += d[(i * 65537 + 13) % 32768]
return s""", """let mut d = Map::new();
for i in 0..32768 { d.put(i, i * 3); }
let mut s = 0;
for i in 0..n { s += d.get((i * 65537 + 13) % 32768); }
s"""),
    "duplicate-update": (15_000_000, """d: dict[int, int] = {1: 2}
for i in range(n):
    d[i % 31] = i
return len(d)""", """let mut d = Map::new();
d.put(1, 2);
for i in 0..n { d.put(i % 31, i); }
d.len()"""),
    "delete-reinsert": (8_000_000, """d: dict[int, int] = {}
for i in range(128):
    d[i] = i
for i in range(n):
    key = i % 128
    del d[key]
    d[key] = i
s = 0
for key in d:
    s = (s * 7 + key) % 999983
return s""", """let mut d = Map::new();
for i in 0..128 { d.put(i, i); }
for i in 0..n { let k = i % 128; d.erase(k); d.put(k, i); }
let mut s = 0;
d.each(|k, _| { s = (s * 7 + k) % 999983; });
s"""),
    "churn": (14_000_000, """d: dict[int, int] = {}
for i in range(n):
    d[i] = i
    del d[i]
return len(d)""", """let mut d = Map::new();
for i in 0..n { d.put(i, i); d.erase(i); }
d.len()"""),
    "ordered-read": (8_000_000, """d: dict[int, int] = {}
for i in range(2048):
    d[(i * 129 + 23) % 2048] = i
s = 0
for j in range(n // 128):
    for key in d:
        s = (s + d[key]) % 10000019
return s""", """let mut d = Map::new();
for i in 0..2048 { d.put((i * 129 + 23) % 2048, i); }
let mut s = 0;
for _ in 0..(n / 128) { d.each(|_, value| { s = (s + value) % 10000019; }); }
s"""),
    "ordered-write": (8_000_000, """d: dict[int, int] = {}
for i in range(2048):
    d[i] = i
for j in range(n // 128):
    for key in d:
        d[key] = d[key] + 1
return d[555]""", """let mut d = Map::new();
for i in 0..2048 { d.put(i, i); }
for _ in 0..(n / 128) { d.update_each(); }
d.get(555)"""),
    "large": (2_000_000, """d: dict[int, int] = {}
for i in range(n):
    d[i * 17 - 23] = i * 19
s = 0
for key in d:
    s += d[key]
return s""", """let mut d = Map::new();
for i in 0..n { d.put(i * 17 - 23, i * 19); }
let mut s = 0;
d.each(|_, value| { s += value; });
s"""),
    "float-values": (12_000_000, """d: dict[int, float] = {}
for i in range(1024):
    d[i] = float(i)
for i in range(n):
    key = i % 1024
    d[key] = d[key] + 0.5
if d[0] > 1.25:
    return len(d)
return 0""", """let mut d = Map::new();
for i in 0..1024 { d.put(i, (i as f64).to_bits() as i64); }
for i in 0..n {
    let key = i % 1024;
    let value = f64::from_bits(d.get(key) as u64) + 0.5;
    d.put(key, value.to_bits() as i64);
}
if f64::from_bits(d.get(0) as u64) > 1.25 { d.len() } else { 0 }"""),
    "alias": (12_000_000, """d: dict[int, int] = {}
d[7] = 0
alias = d
for i in range(n):
    alias[7] = d[7] + 1
if alias is d:
    return d[7]
return 0""", """let mut d = Map::new();
d.put(7, 0);
let alias = std::ptr::addr_of_mut!(d);
for _ in 0..n {
    let next = d.get(7) + 1;
    unsafe { (*alias).put(7, next); }
}
if std::ptr::eq(alias, &d) { d.get(7) } else { 0 }"""),
    "function-return": (1_000_000, """s = 0
for i in range(n):
    d = fresh(i)
    s += d[1]
return s""", """let mut s = 0;
for i in 0..n {
    let d = fresh(i);
    s += d.get(1);
}
s"""),
}


def collision_key(value):
    bits = (1 << 64) - 1
    value = ((value ^ (value >> 30)) * 0xbf58476d1ce4e5b9) & bits
    value = ((value ^ (value >> 27)) * 0x94d049bb133111eb) & bits
    return (value ^ (value >> 31)) & 63


colliding = [i for i in range(8192) if collision_key(i) == 0][:40]
CASES["collisions"] = (
    5_000_000,
    "d = {" + ", ".join(f"{key}: {key}" for key in colliding) + "}\ns = 0\n"
    + f"for i in range(n):\n    s += d[{colliding[-1]}]\nreturn s",
    "let mut d = Map::new();\n" + "".join(f"d.put({key}, {key});\n" for key in colliding)
    + f"let mut s = 0;\nfor _ in 0..n {{ s += d.get({colliding[-1]}); }}\ns",
)
CASES["many-live"] = (
    250_000,
    "".join(f"d{i}: dict[int, int] = {{}}\n" for i in range(8))
    + "for k in range(n):\n" + "".join(f"    d{i}[k] = k + {i}\n" for i in range(8))
    + "return " + " + ".join(f"len(d{i})" for i in range(8)),
    "".join(f"let mut d{i} = Map::new();\n" for i in range(8))
    + "for k in 0..n {\n" + "".join(f"    d{i}.put(k, k + {i});\n" for i in range(8))
    + "}\n" + " + ".join(f"d{i}.len()" for i in range(8)),
)


ORDERED = """use indexmap::IndexMap;
struct Map(IndexMap<i64, i64>);
impl Map {
    fn new() -> Self { Self(IndexMap::new()) }
    fn len(&self) -> i64 { self.0.len().try_into().unwrap() }
    fn put(&mut self, k: i64, v: i64) { self.0.insert(k, v); }
    fn has(&self, k: i64) -> bool { self.0.contains_key(&k) }
    fn get(&self, k: i64) -> i64 { self.0[&k] }
    fn erase(&mut self, k: i64) { self.0.shift_remove(&k).unwrap(); }
    fn each(&self, mut apply: impl FnMut(i64, i64)) {
        for (&k, &v) in &self.0 { apply(k, v); }
    }
    fn update_each(&mut self) { for v in self.0.values_mut() { *v += 1; } }
}
"""

MATCHED = """use std::ptr::{null_mut, NonNull};
#[repr(C)]
struct Descriptor {
    buckets: *mut u32, entries: *mut [i64; 2], live: *mut u8,
    len: u64, entry_len: u64, entry_cap: u64, bucket_cap: u64, bucket_used: u64,
}
unsafe extern "C" {
    fn pyr_native_dict_new(out: *mut *mut Descriptor, reserve: u64, shared: u64) -> i32;
    fn pyr_native_dict_set(dict: *mut Descriptor, key: i64, v: u64) -> i32;
    fn pyr_native_dict_delete(dict: *mut Descriptor, key: i64) -> i32;
    fn pyr_native_dict_find(dict: *const Descriptor, key: i64) -> i64;
    fn pyr_native_dict_next(dict: *const Descriptor, previous: i64) -> i64;
    fn pyr_native_dict_drop(dict: *mut Descriptor);
}
struct Map(NonNull<Descriptor>);
impl Drop for Map { fn drop(&mut self) { unsafe { pyr_native_dict_drop(self.0.as_ptr()) } } }
impl Map {
    fn new() -> Self {
        let mut out = null_mut();
        assert_eq!(unsafe { pyr_native_dict_new(&mut out, 0, 0) }, 0);
        Self(NonNull::new(out).unwrap())
    }
    fn len(&self) -> i64 { unsafe { self.0.as_ref().len as i64 } }
    fn put(&mut self, k: i64, v: i64) {
        assert_eq!(unsafe { pyr_native_dict_set(self.0.as_ptr(), k, v as u64) }, 0);
    }
    fn has(&self, k: i64) -> bool { unsafe { pyr_native_dict_find(self.0.as_ptr(), k) >= 0 } }
    fn get(&self, k: i64) -> i64 {
        let row = unsafe { pyr_native_dict_find(self.0.as_ptr(), k) };
        assert!(row >= 0);
        unsafe { (*self.0.as_ref().entries.offset(row as isize))[1] }
    }
    fn erase(&mut self, k: i64) {
        assert_eq!(unsafe { pyr_native_dict_delete(self.0.as_ptr(), k) }, 0);
    }
    fn each(&self, mut apply: impl FnMut(i64, i64)) {
        let mut row = -1;
        loop {
            row = unsafe { pyr_native_dict_next(self.0.as_ptr(), row) };
            if row < 0 { break; }
            let [k, v] = unsafe { *self.0.as_ref().entries.offset(row as isize) };
            apply(k, v);
        }
    }
    fn update_each(&mut self) {
        let mut row = -1;
        loop {
            row = unsafe { pyr_native_dict_next(self.0.as_ptr(), row) };
            if row < 0 { break; }
            unsafe { (*self.0.as_ref().entries.offset(row as isize))[1] += 1; }
        }
    }
}
"""


def check(command, **kwargs):
    subprocess.run(command, check=True, **kwargs)


def build(folder, compiler, selected, previous):
    py_helpers = "def fresh(x: int) -> dict[int, int]:\n    return {1: x}\n\n"
    rust_helpers = "fn fresh(x: i64) -> Map { let mut d = Map::new(); d.put(1, x); d }\n"
    sources = {}
    for name in selected:
        _, python, _ = CASES[name]
        source = folder / f"{name}.py"
        program = ((py_helpers if name == "function-return" else "")
                   + "def kernel(n: int) -> int:\n" + indent(python, "    ")
                   + "\nprint(kernel(int(input())))\n")
        if previous:
            source = previous / f"{name}.py"
            assert source.read_text() == program, name
        else:
            source.write_text(program)
        sources[name] = source
        check([compiler, "build", source, "-O2", "-o", folder / name])
    if previous:
        return previous / "control/target/release/dict-controls", previous / "matched", sources
    rust_functions = "\n".join(f"fn f_{name.replace('-', '_')}(n: i64) -> i64 {{\n{rust}\n}}"
                               for name, (_, _, rust) in CASES.items())
    branches = "\n".join(f'"{name}" => f_{name.replace("-", "_")}(n),' for name in CASES)
    entry = """fn main() {
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        let n: i64 = input.trim().parse().unwrap();
        let case = std::env::args().nth(1).unwrap();
        let value = match case.as_str() {
        """ + branches + """_ => unreachable!() };
        println!("{value}");
    }"""
    crate = folder / "control"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    (crate / "Cargo.toml").write_text("""[package]
name = "dict-controls"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
indexmap = "=2.15.0"
[profile.release]
opt-level = 2
overflow-checks = true
""")
    (crate / "src/main.rs").write_text(ORDERED + rust_helpers + rust_functions + entry)
    check(["cargo", "build", "--offline", "--release", "--target-dir", crate / "target"], cwd=crate)
    support = folder / "dict-support.o"
    check(["cc", "-std=c11", "-O2", "-fPIC", "-ffunction-sections", "-c",
           Path(__file__).resolve().parents[1] / "src/backend/dict_support.c",
           "-o", support])
    matched_source = folder / "matched.rs"
    matched_source.write_text(MATCHED + rust_helpers + rust_functions + entry)
    matched = folder / "matched"
    check(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
           f"-Clink-arg={support}", matched_source, "-o", matched])
    return crate / "target/release/dict-controls", matched, sources


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--samples", type=int, default=15)
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--only", action="append", choices=CASES)
    parser.add_argument("--reuse", type=Path, help="Reuse paired samples only when the measured ELF hash is identical")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    probe = folder / "peak-rss"
    check(["cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", probe])
    selected = args.only or list(CASES)
    previous = args.reuse.resolve() if args.reuse else None
    ordered, matched, sources = build(folder, args.compiler.resolve(), selected, previous)
    prior = json.loads((previous / "results.json").read_text()) if previous else {}
    cpu = cpu_pin()
    result = {"compiler_sha256": hashlib.sha256(args.compiler.read_bytes()).hexdigest(),
              "cpu": cpu, "samples": args.samples, "cases": {}}
    for name in selected:
        repeat = CASES[name][0]
        if args.quick:
            repeat = max(10_000, repeat // 20)
        elf_sha256 = hashlib.sha256((folder / name).read_bytes()).hexdigest()
        old = prior.get("cases", {}).get(name)
        if (old and old["iterations"] == repeat and old["elf_sha256"] == elf_sha256
                and prior["samples"] >= args.samples and prior["cpu"] == cpu
                and all(metric["verdict"] == "PASS"
                        for pair in old["metrics"].values() for metric in pair.values())):
            result["cases"][name] = dict(old, source=str(sources[name]), reused_from=prior["compiler_sha256"])
            save(folder / "results.json", result)
            print(name, "same ELF; paired measurements reused", flush=True)
            continue
        bins = {"native": [folder / name], "ordered": [ordered, name],
                "matched": [matched, name]}
        samples, peaks = [], []
        for i in range(args.samples):
            order = tuple(bins) if i % 2 == 0 else tuple(reversed(bins))
            pair = {key: [run(bins[key], size) for size in (0, repeat)] for key in order}
            for index in (0, 1):
                got = {(row[index]["status"], row[index]["output"]) for row in pair.values()}
                assert len(got) == 1 and next(iter(got))[0] == 0, (name, pair)
            samples.append(pair)
            peaks.append({key: rss_probe(probe, bins[key], repeat) for key in order})
        time = {key: [row[key][1]["cpu_ns"] - row[key][0]["cpu_ns"] for row in samples] for key in bins}
        rss = {key: [row[key]["peak_rss_kib"] for row in peaks] for key in bins}
        metrics = {}
        for key in ("ordered", "matched"):
            if min(time[key] + time["native"]) >= 20_000_000:
                speed = summarize([a / b for a, b in zip(time[key], time["native"])], .90, True)
            else:
                speed = {"verdict": "MEASUREMENT_UNRESOLVED"}
            memory = summarize([a / b for a, b in zip(rss["native"], rss[key])], 1.20, False)
            metrics[key] = {"cpu": speed, "rss": memory}
        result["cases"][name] = {"iterations": repeat, "metrics": metrics, "cpu": samples,
                                 "rss": peaks, "cpu_median_ns": {key: statistics.median(v) for key, v in time.items()},
                                 "source": str(sources[name]), "elf_sha256": elf_sha256}
        save(folder / "results.json", result)
        print(name, json.dumps(metrics), flush=True)


if __name__ == "__main__":
    main()
