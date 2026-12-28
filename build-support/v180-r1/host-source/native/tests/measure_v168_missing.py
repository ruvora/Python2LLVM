"""Measure V168's missing-key payload across separately linked calls."""

import argparse
import os
from pathlib import Path
import re
import subprocess

from benchmark import run, save
from benchmark_reference_dicts import digest
from stabilize_reference_dicts import measure
import stabilize_reference_dicts


SOURCE = '''def missing(flag: bool) -> int:
    d: dict[str, str] = {"present": "body"}
    key = "absent!"
    if flag:
        key = "absent-second"
    return len(d[key])
print(missing(True))
'''

PERSISTENT_SOURCE = '''def missing(d: dict[str, str], flag: bool) -> int:
    key = "absent!"
    if flag:
        key = "absent-second"

    return len(d[key])
print(missing({"present": "body"}, True))
'''

DRIVER = """
#include <inttypes.h>
#include <stdio.h>
#include <stdint.h>
#ifdef PERSISTENT_TABLE
void *bench_setup(void);
void bench_cleanup(void *table);
uint64_t bench_missing(void *table, uint64_t flag);
#else
uint64_t bench_missing(uint64_t flag);
#endif
int bench_run(void) {
    uint64_t n, sum = 0;
    if (scanf("%" SCNu64, &n) != 1) return 2;
#ifdef PERSISTENT_TABLE
    void *table = bench_setup();
    if (!table) return 4;
#endif
    for (uint64_t i = 0; i < n; ++i) {
#ifdef PERSISTENT_TABLE
        uint64_t result = bench_missing(table, i & 1);
        if (!result) {
            bench_cleanup(table);
            return 3;
        }
#else
        uint64_t result = bench_missing(i & 1);
        if (!result) return 3;
#endif
        sum += result;
    }
#ifdef PERSISTENT_TABLE
    bench_cleanup(table);
#endif
    printf("%" PRIu64 "\\n", sum);
    return 0;
}
"""

WRAPPER = """
define i64 @bench_missing(i64 %i) {
  %flag = trunc i64 %i to i1
  %payload = alloca { ptr, i64, i64, i64, ptr }, align 8
  %call = call { i64, i32, i32 } @KERNEL(i1 %flag, ptr %payload)
  %status = extractvalue { i64, i32, i32 } %call, 1
  %missing = icmp eq i32 %status, 14
  br i1 %missing, label %read, label %bad
read:
  %line = extractvalue { i64, i32, i32 } %call, 2
  %line64 = zext i32 %line to i64
  %len.addr = getelementptr { ptr, i64, i64, i64, ptr }, ptr %payload, i32 0, i32 1
  %len = load i64, ptr %len.addr, align 8
  %addr = load ptr, ptr %payload, align 8
  %last = sub i64 %len, 1
  %byte.addr = getelementptr i8, ptr %addr, i64 %last
  %byte = load i8, ptr %byte.addr
  %byte64 = zext i8 %byte to i64
  %base = add i64 %line64, %len
  %checksum = add i64 %base, %byte64
  ret i64 %checksum
bad:
  ret i64 0
}
"""

NATIVE_SETUP = """
#include <stddef.h>
#include <stdint.h>
typedef struct { const unsigned char *data; uint64_t points, kind, bytes; void *owner; } View;
extern int32_t pyr_native_strrefdict_new(void **, uint64_t, uint64_t);
extern int32_t pyr_native_strrefdict_set(void *, const View *, const View *, uint64_t, uint64_t, void **, void **);
extern void pyr_native_strrefdict_drop(void *);
void *bench_setup(void) {
    void *table = NULL;
    const View key = {(const unsigned char *)"present", 7, 9, 7, NULL};
    const View value = {(const unsigned char *)"body", 4, 9, 4, NULL};
    if (pyr_native_strrefdict_new(&table, 1, 0)) return NULL;
    if (pyr_native_strrefdict_set(table, &key, &value, 2, 1, NULL, NULL)) {
        pyr_native_strrefdict_drop(table);
        return NULL;
    }
    return table;
}
void bench_cleanup(void *table) { pyr_native_strrefdict_drop(table); }
"""

RUST = """
#[cfg(not(matched))]
use indexmap::IndexMap;
#[cfg(any(matched, persistent_table))]
use std::ffi::c_void;
#[cfg(matched)]
use std::ptr::null_mut;

#[cfg(matched)]
#[repr(C)]
struct View { data: *const u8, points: u64, kind: u64, bytes: u64, owner: *mut c_void }
#[cfg(matched)]
fn view(text: &str) -> View {
    View { data: text.as_ptr(), points: text.len() as u64, kind: 9, bytes: text.len() as u64, owner: null_mut() }
}
#[cfg(matched)]
unsafe extern "C" {
    fn pyr_native_strrefdict_new(out: *mut *mut c_void, cap: u64, shared: u64) -> i32;
    fn pyr_native_strrefdict_drop(dict: *mut c_void);
    fn pyr_native_strrefdict_find_static_parts(dict: *const c_void, data: *const u8,
        points: u64, kind: u64, bytes: u64) -> i64;
    fn pyr_native_strrefdict_set(dict: *mut c_void, key: *const View, value: *const View,
        static_key: u64, static_value: u64, key_move: *mut *mut c_void, value_move: *mut *mut c_void) -> i32;
}

#[unsafe(no_mangle)]
#[cfg(not(persistent_table))]
pub extern "C" fn bench_missing(flag: u64) -> u64 {
    let key = if flag != 0 { "absent-second" } else { "absent!" };
    error_checksum(lookup(key))
}

fn error_checksum(data: Result<usize, (u64, &'static str)>) -> u64 {
    let (line, payload) = match data {
        Err(error) => error,
        Ok(_) => return 0,
    };
    line + payload.len() as u64 + u64::from(*payload.as_bytes().last().unwrap())
}

#[cfg(not(persistent_table))]
fn lookup(key: &'static str) -> Result<usize, (u64, &'static str)> {
    #[cfg(not(matched))]
    {
        let mut d = IndexMap::with_capacity(1);
        d.insert("present", "body");
        d.get(key).map(|v| v.len()).ok_or((6, key))
    }
    #[cfg(matched)]
    unsafe {
        let mut d = null_mut();
        assert_eq!(pyr_native_strrefdict_new(&mut d, 1, 0), 0);
        assert_eq!(pyr_native_strrefdict_set(d, &view("present"), &view("body"),
                                            2, 1, null_mut(), null_mut()), 0);
        let k = view(key);
        let row = pyr_native_strrefdict_find_static_parts(d, k.data, k.points, k.kind, k.bytes);
        pyr_native_strrefdict_drop(d);
        assert!(row < 0);
        Err((6, key))
    }
}

#[cfg(all(persistent_table, not(matched)))]
type Table = IndexMap<&'static str, &'static str>;

#[cfg(persistent_table)]
#[unsafe(no_mangle)]
pub extern "C" fn bench_setup() -> *mut c_void {
    #[cfg(not(matched))]
    {
        let mut table = Box::new(Table::with_capacity(1));
        table.insert("present", "body");
        Box::into_raw(table).cast()
    }
    #[cfg(matched)]
    unsafe {
        let mut table = null_mut();
        assert_eq!(pyr_native_strrefdict_new(&mut table, 1, 0), 0);
        assert_eq!(pyr_native_strrefdict_set(table, &view("present"), &view("body"),
                                            2, 1, null_mut(), null_mut()), 0);
        table
    }
}

#[cfg(persistent_table)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bench_cleanup(table: *mut c_void) {
    #[cfg(not(matched))]
    unsafe { drop(Box::from_raw(table.cast::<Table>())); }
    #[cfg(matched)]
    unsafe { pyr_native_strrefdict_drop(table); }
}

#[cfg(persistent_table)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bench_missing(table: *mut c_void, flag: u64) -> u64 {
    let key = if flag != 0 { "absent-second" } else { "absent!" };
    #[cfg(not(matched))]
    let result = unsafe { &*table.cast::<Table>() }.get(key).map(|v| v.len()).ok_or((6, key));
    #[cfg(matched)]
    let result = {
        let k = view(key);
        let row = unsafe { pyr_native_strrefdict_find_static_parts(table, k.data, k.points, k.kind, k.bytes) };
        assert!(row < 0);
        Err((6, key))
    };
    error_checksum(result)
}
unsafe extern "C" { fn bench_run() -> i32; }
fn main() { std::process::exit(unsafe { bench_run() }); }
"""


def checked(*command, **options):
    subprocess.run(command, check=True, **options)


def prepare(compiler, folder, cpu, persistent=False, batch_groups=None):
    source = folder / "source.py"
    source.write_text(PERSISTENT_SOURCE if persistent else SOURCE)
    source_elf = folder / "source"
    checked(compiler, "build", source, "-O2", "-o", source_elf)
    diagnosis = subprocess.run([source_elf], capture_output=True)
    assert diagnosis.returncode == 1 and diagnosis.stderr.endswith(b":6: KeyError: 'absent-second'\n")
    (folder / "diagnosis.txt").write_bytes(diagnosis.stderr)
    ir = Path(f"{source_elf}.ll").read_text()
    prefix = "ptr [^,]+, i1 " if persistent else "i1 "
    [kernel] = re.findall(r"define internal \{ i64, i32, i32 \} @(\w+_missing)\(" + prefix, ir)
    wrapped, obj = folder / "wrapper.ll", folder / "wrapper.o"
    wrapper = WRAPPER.replace("KERNEL", kernel)
    if persistent:
        wrapper = wrapper.replace("bench_missing(i64", "bench_missing(ptr %table, i64")
        wrapper = wrapper.replace(f"@{kernel}(i1", f"@{kernel}(ptr %table, i1")
    wrapped.write_text(ir.replace("define i32 @main()", "define internal i32 @main()") + wrapper)
    optimized = folder / "wrapper.opt.ll"
    checked("opt-19", "-S", "-passes=default<O2>", wrapped, "-o", optimized)
    checked("llc-19", "-filetype=obj", "-relocation-model=pic", optimized, "-o", obj)
    driver, driver_obj = folder / "driver.c", folder / "driver.o"
    driver.write_text(DRIVER)
    driver_flags = ["-DPERSISTENT_TABLE"] if persistent else []
    checked("cc", "-O2", *driver_flags, "-c", driver, "-o", driver_obj)
    main = folder / "main.c"
    main.write_text("int bench_run(void); int main(void) { return bench_run(); }\n" +
                    (NATIVE_SETUP if persistent else ""))
    objects = sorted(folder.glob("source.*.o"))
    native = folder / "native"
    checked("cc", "-O2", "-Wl,--gc-sections", main, obj, driver_obj, *objects, "-o", native)
    matched = folder / "matched"
    rust = folder / "matched.rs"
    rust.write_text(RUST)
    rust_flags = ["--cfg", "persistent_table"] if persistent else []
    checked("rustc", "--edition=2024", "--cfg", "matched", *rust_flags, "-Copt-level=2", "-Coverflow-checks=yes",
            "-Clink-arg=-Wl,--gc-sections", *[f"-Clink-arg={obj}" for obj in [driver_obj, *objects]],
            rust, "-o", matched)
    crate = folder / "control"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    (crate / "src/main.rs").write_text(RUST)
    (crate / "Cargo.toml").write_text(
        '[package]\nname="v168-error-control"\nversion="0.1.0"\nedition="2024"\n[workspace]\n'
        '[dependencies]\nindexmap="=2.15.0"\n[profile.release]\nopt-level=2\noverflow-checks=true\n'
        '[lints.rust]\nunexpected_cfgs = { level = "warn", check-cfg = ["cfg(matched)", "cfg(persistent_table)"] }\n')
    (crate / "build.rs").write_text(f'fn main() {{ println!("cargo:rustc-link-arg={driver_obj}"); }}')
    env = os.environ.copy()
    if persistent:
        env["RUSTFLAGS"] = f'{env.get("RUSTFLAGS", "")} --cfg persistent_table'
    checked("cargo", "build", "--offline", "--release", "--target-dir", crate / "target", cwd=crate, env=env)
    indexmap = crate / "target/release/v168-error-control"
    checked("cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", folder / "peak-rss")
    apps = {"native": [str(native)], "indexmap": [str(indexmap)], "matched": [str(matched)]}
    checks = [run(app, 20) for app in apps.values()]
    assert all(c["status"] == 0 and c["output"] == checks[0]["output"] for c in checks), checks
    assert "bench_missing" in subprocess.check_output(["objdump", "-d", native], text=True)
    name = "missing-payload-prebuilt" if persistent else "missing-payload"
    count, groups = (2_000_000, 4) if persistent else (450_000, 2)
    if batch_groups is not None:
        groups = batch_groups
    save(folder / "protocol.json", {
        "pairs": 15, "net_cpu_floor_ns": 20_000_000, "compiler_sha256": digest(compiler),
        "harness_sha256": digest(Path(stabilize_reference_dicts.__file__)), "cpu": cpu,
        "cases": {name: {"count": count, "groups": groups, "apps": apps,
                                     "elfs": {arm: digest(Path(app[0])) for arm, app in apps.items()}}},
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("prepare", "measure"))
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=5)
    parser.add_argument("--persistent-table", action="store_true")
    parser.add_argument("--groups", type=int, choices=(2, 4, 8, 16, 24, 32))
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    if args.phase == "prepare":
        prepare(args.compiler.resolve(), folder, args.cpu, args.persistent_table, args.groups)
    else:
        measure(folder, args.compiler.resolve(), args.cpu)


if __name__ == "__main__":
    main()
