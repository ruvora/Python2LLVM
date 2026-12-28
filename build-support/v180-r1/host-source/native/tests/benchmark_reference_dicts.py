"""Measure two V168 workloads against IndexMap and the same C storage."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
from textwrap import indent

from benchmark import cpu_pin, rss_probe, run, save, summarize
from benchmark_strdict import PY_HELPER

CASES = {
    "borrowed-lookup": (4_000_000, """
d: dict[str, str] = {"a": "one", "b": "four"}
total = 0
for i in range(n):
    key = "a"
    if (total + i) % 5 == 0:
        key = "b"
    total += len(d[key])
return total"""),
    "owned-growth": (500_000, """
d: dict[str, str] = {}
for i in range(n):
    key = letters(i)
    d[key] = key + "!"
return len(d)"""),
}

RUST = """
#[cfg(not(matched))]
use indexmap::IndexMap;

#[cfg(matched)]
mod storage {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    #[repr(C)]
    struct View {
        data: *const u8, length: u64, kind: u64, extent: u64, owner: *mut c_void,
    }
    impl View {
        fn borrowed(value: &str) -> Self {
            let len = value.len() as u64;
            Self { data: value.as_ptr(), length: len, kind: 9, extent: len, owner: null_mut() }
        }
    }
    unsafe extern "C" {
        fn pyr_native_strrefdict_new(out: *mut *mut c_void, capacity: u64, shared: u64) -> i32;
        fn pyr_native_strrefdict_drop(dict: *mut c_void);
        fn pyr_native_strrefdict_set(dict: *mut c_void, key: *const View, value: *const View,
            static_key: u64, static_value: u64, key_move: *mut *mut c_void, value_move: *mut *mut c_void) -> i32;
        fn pyr_native_strrefdict_find_static_parts(dict: *mut c_void, data: *const u8,
            length: u64, kind: u64, extent: u64) -> i64;
        fn pyr_native_strrefdict_value(out: *mut View, dict: *mut c_void, row: u64, borrow: u64) -> i32;
        fn malloc(bytes: usize) -> *mut c_void;
    }
    pub struct Map(*mut c_void);
    impl Map {
        pub fn new(capacity: u64) -> Self {
            let mut dict = null_mut();
            assert_eq!(unsafe { pyr_native_strrefdict_new(&mut dict, capacity, 0) }, 0);
            Self(dict)
        }
        pub fn set(&mut self, key: &'static str, value: &'static str) {
            assert_eq!(unsafe {
                pyr_native_strrefdict_set(self.0, &View::borrowed(key), &View::borrowed(value), 2, 1, null_mut(), null_mut())
            }, 0);
        }
        pub fn set_owned(&mut self, key: &str) {
            let len = key.len() + 1;
            let mut key_owner = unsafe { malloc(key.len()) };
            let mut owner = unsafe { malloc(len) };
            assert!(!key_owner.is_null() && !owner.is_null());
            unsafe {
                std::ptr::copy_nonoverlapping(key.as_ptr(), key_owner.cast::<u8>(), len - 1);
                std::ptr::copy_nonoverlapping(key.as_ptr(), owner.cast::<u8>(), len - 1);
                *owner.cast::<u8>().add(len - 1) = b'!';
            }
            let key = View { data: key_owner.cast(), length: len as u64 - 1, kind: 9,
                extent: len as u64 - 1, owner: key_owner };
            let value = View { data: owner.cast(), length: len as u64, kind: 9, extent: len as u64, owner };
            assert_eq!(unsafe {
                pyr_native_strrefdict_set(self.0, &key, &value, 0, 0, &mut key_owner, &mut owner)
            }, 0);
            assert!(key_owner.is_null() && owner.is_null());
        }
        pub fn get_len(&self, key: &'static str) -> u64 {
            let key = View::borrowed(key);
            let row = unsafe {
                pyr_native_strrefdict_find_static_parts(self.0, key.data, key.length, key.kind, key.extent)
            };
            assert!(row >= 0);
            let mut value = View::borrowed("");
            assert_eq!(unsafe { pyr_native_strrefdict_value(&mut value, self.0, row as u64, 1) }, 0);
            value.length
        }
        pub fn len(&self) -> u64 {
            // Match the emitted load from the stable descriptor.
            unsafe { *self.0.cast::<u64>().add(3) }
        }
    }
    impl Drop for Map {
        fn drop(&mut self) { unsafe { pyr_native_strrefdict_drop(self.0) } }
    }
}

fn lookup(n: usize) -> u64 {
    #[cfg(matched)]
    let mut d = storage::Map::new(2);
    #[cfg(not(matched))]
    let mut d = IndexMap::with_capacity(2);
    #[cfg(matched)]
    { d.set("a", "one"); d.set("b", "four"); }
    #[cfg(not(matched))]
    { d.insert("a", "one"); d.insert("b", "four"); }
    let mut total = 0;
    for i in 0..n {
        let key = if (total + i as u64) % 5 == 0 { "b" } else { "a" };
        #[cfg(matched)]
        { total += d.get_len(key); }
        #[cfg(not(matched))]
        { total += d[key].len() as u64; }
    }
    total
}

fn growth(n: usize) -> u64 {
    #[cfg(matched)]
    let mut d = storage::Map::new(0);
    #[cfg(not(matched))]
    let mut d = IndexMap::<String, String>::new();
    let a = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_+";
    for i in 0..n {
        let raw = [a[i&63], a[(i>>6)&63], a[(i>>12)&63], a[(i>>18)&63]];
        let key = std::str::from_utf8(&raw).unwrap();
        #[cfg(matched)]
        d.set_owned(key);
        #[cfg(not(matched))]
        {
            let mut value = String::with_capacity(5);
            value.push_str(key);
            value.push('!');
            d.insert(key.to_owned(), value);
        }
    }
    d.len() as u64
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let n = input.trim().parse().unwrap();
    let name = std::env::args().nth(1).unwrap();
    let output = match name.as_str() {
        "borrowed-lookup" => lookup(n), "owned-growth" => growth(n), _ => unreachable!()
    };
    println!("{output}");
}
"""


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--release-cpu", type=int)
    options = parser.parse_args()
    compiler, out = options.compiler.resolve(), options.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    for name, (_, body) in CASES.items():
        source = out / f"{name}.py"
        source.write_text(PY_HELPER + "def kernel(n: int) -> int:\n" +
                          indent(body.strip(), "    ") + "\nprint(kernel(int(input())))\n")
        subprocess.run([compiler, "build", source, "-O2", "-o", out / name], check=True)
    crate = out / "control"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    (crate / "Cargo.toml").write_text(
        '[package]\nname="reference-dict-control"\nversion="0.1.0"\nedition="2024"\n'
        '[workspace]\n[dependencies]\nindexmap="=2.15.0"\n'
        '[lints.rust]\nunexpected_cfgs = { level = "warn", check-cfg = ["cfg(matched)"] }\n'
        '[profile.release]\nopt-level=2\noverflow-checks=true\n')
    source = crate / "src/main.rs"
    source.write_text(RUST)
    subprocess.run(["cargo", "build", "--offline", "--release", "--target-dir", crate / "target"],
                   cwd=crate, check=True)
    probe = out / "peak-rss"
    subprocess.run(["cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", probe], check=True)
    indexmap = crate / "target/release/reference-dict-control"
    if options.release_cpu is not None:
        os.sched_setaffinity(0, {options.release_cpu})
    report = {"purpose": "release workload" if options.release_cpu is not None else "exploratory pilot",
              "cpu": cpu_pin(), "samples": 15 if options.release_cpu is not None else 9, "net_cpu_floor_ns": 20_000_000,
              "compiler_sha256": digest(compiler), "cases": {}}
    for name, (count, _) in CASES.items():
        objects = sorted(out.glob(f"{name}.*.o"))
        matched = out / f"{name}-matched"
        subprocess.run(["rustc", "--edition=2024", "--cfg", "matched", "-Copt-level=2", "-Coverflow-checks=yes",
                        "-Clink-arg=-Wl,--gc-sections", *[f"-Clink-arg={obj}" for obj in objects],
                        source, "-o", matched], check=True)
        apps = {"native": [out / name], "indexmap": [indexmap, name], "matched": [matched, name]}
        samples = []
        for i in range(report["samples"]):
            sample = {}
            order = ("native", "indexmap", "matched")
            for arm in order[i % 3:] + order[:i % 3]:
                app = apps[arm]
                sample[arm] = {n: run(app, n) for n in ((0, count) if i % 2 else (count, 0))}
                sample[arm]["rss"] = rss_probe(probe, app, count)
            for n in (0, count):
                assert len({sample[arm][n]["output"] for arm in order}) == 1, sample
                assert all(sample[arm][n]["status"] == 0 for arm in order), sample
            samples.append(sample)
        row = {"input": count, "samples": samples, "elfs": {arm: digest(app[0]) for arm, app in apps.items()}}
        for control in ("indexmap", "matched"):
            times = [[sample[arm][count]["cpu_ns"] - sample[arm][0]["cpu_ns"]
                      for arm in ("native", control)] for sample in samples]
            rss = [sample["native"]["rss"]["peak_rss_kib"] / sample[control]["rss"]["peak_rss_kib"]
                   for sample in samples]
            cpu = summarize([rust / native for native, rust in times], 0.90, True)
            if min(min(pair) for pair in times) < report["net_cpu_floor_ns"]:
                cpu["verdict"] = "MEASUREMENT_UNRESOLVED"
            row[control] = {"cpu": cpu, "rss": summarize(rss, 1.20, False)}
        report["cases"][name] = row
        save(out / "results.json", report)
        print(name, {arm: row[arm] for arm in ("indexmap", "matched")}, flush=True)


if __name__ == "__main__":
    main()
