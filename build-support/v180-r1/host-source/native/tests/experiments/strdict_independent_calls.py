"""Measure the original long-lookups kernel across separately linked calls."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, rss_probe, run, save, summarize
from benchmark_strdict import CASES, MATCHED, PRACTICAL, RUST_HELPER, SIP_INDEXMAP


NATIVE_WRAPPER = """
define i32 @bench_kernel(i64 %input, ptr %output) {
entry:
  %payload = alloca { ptr, i64, i64, i64, ptr }, align 8
  %result = call { i64, i32, i32 } @KERNEL(i64 %input, ptr %payload)
  %value = extractvalue { i64, i32, i32 } %result, 0
  %status = extractvalue { i64, i32, i32 } %result, 1
  %line = extractvalue { i64, i32, i32 } %result, 2
  %missing = icmp eq i32 %status, 14
  br i1 %missing, label %diagnose, label %return

diagnose:
  call void @pyr_native_strdict_key_error(ptr @SOURCE, i32 %line, ptr %payload)
  br label %return

return:
  store i64 %value, ptr %output, align 8
  ret i32 %status
}
"""

DRIVER = r"""
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
int bench_kernel(int64_t input, int64_t *output);

int bench_run(void) {
    uint64_t calls;
    if (scanf("%" SCNu64, &calls) != 1 || calls > UINT64_MAX / 76) return 2;
    uint64_t checksum = 0;
    int64_t value;
    int status = bench_kernel(0, &value);
    if (status || value) return status ? status : 2;
    for (uint64_t i = 0; i < calls; ++i) {
        status = bench_kernel((int64_t)(3 + (i & 1)), &value);
        if (status) return status;
        checksum += (uint64_t)value;
    }
    printf("%" PRIu64 "\n", checksum);
    return 0;
}
"""

RUST_WRAPPER = """
unsafe extern "C" { fn bench_run() -> i32; }

#[unsafe(no_mangle)]
pub extern "C" fn bench_kernel(input: i64, output: &mut i64) -> i32 {
    *output = original(input);
    0
}

fn main() {
    SELF_TEST
    let status = unsafe { bench_run() };
    if status != 0 { std::process::exit(status); }
}
"""


def sha(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def check(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def build(folder, compiler, source):
    original = folder / "original"
    check(compiler, "build", source, "-O2", "-o", original)
    original_ir = original.with_suffix(".ll").read_text()
    [kernel] = re.findall(r"^define internal \{ i64, i32, i32 \} @(\w+_kernel)\(i64 ", original_ir, re.M)
    [source_marker] = re.findall(r"call void @pyr_native_strdict_key_error\(ptr @(\d+),", original_ir)
    assert original_ir.count("define i32 @main()") == 1
    wrapper = NATIVE_WRAPPER.replace("KERNEL", kernel).replace("SOURCE", source_marker)
    wrapped = folder / "kernel-wrapper.ll"
    wrapped.write_text(original_ir.replace("define i32 @main()", "define internal i32 @main()") + wrapper)
    optimized = folder / "kernel-wrapper.opt.ll"
    check("opt-19", "-S", "-passes=default<O2>", wrapped, "-o", optimized)
    wrapped_ir = optimized.read_text()
    assert re.search(r"call i64 @pyr_native_strdict_find(?:_static)?_parts\(", wrapped_ir)
    assert "mul i64" in wrapped_ir
    obj = folder / "kernel-wrapper.o"
    support = original.with_suffix(".strdict.o")
    check("llc-19", "-filetype=obj", "-relocation-model=pic", optimized, "-o", obj)
    driver = folder / "driver.c"
    driver.write_text(DRIVER)
    driver_obj = folder / "driver.o"
    check("cc", "-O2", "-c", driver, "-o", driver_obj)
    main = folder / "main.c"
    main.write_text("int bench_run(void); int main(void) { return bench_run(); }\n")
    native = folder / "native"
    check("cc", "-O2", main, driver_obj, obj, support, "-o", native)
    [(_, _, _, rust)] = [row for row in CASES if row[0] == "long-lookups"]
    function = "fn original(n:i64)->i64 {\n" + rust + "\n}\n"
    practical = PRACTICAL
    sip = SIP_INDEXMAP + practical.replace(
        "IndexMap<String,i64>", "IndexMap<String,i64,BuildHasherDefault<CanonicalSip>>"
    ).replace("IndexMap::new()", "IndexMap::default()")
    crate = folder / "control"
    (crate / "src/bin").mkdir(parents=True, exist_ok=True)
    (crate / "Cargo.toml").write_text("""[package]
name = "strdict-independent-calls"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
indexmap = "=2.15.0"
[profile.release]
opt-level = 2
overflow-checks = true
""")
    for name, engine in (("indexmap", practical), ("indexmap-sip", sip)):
        entry = RUST_WRAPPER.replace("SELF_TEST", "verify_sip();" if name == "indexmap-sip" else "")
        (crate / f"src/bin/{name}.rs").write_text(engine + RUST_HELPER + function + entry)
    (crate / "build.rs").write_text(
        "fn main(){println!(\"cargo:rustc-link-arg={}\", "
        + json.dumps(str(driver_obj)) + ");}\n"
    )
    check("cargo", "build", "--offline", "--release", "--target-dir", crate / "target", cwd=crate)
    matched_source = folder / "matched.rs"
    matched_source.write_text(MATCHED + RUST_HELPER + function + RUST_WRAPPER.replace("SELF_TEST", ""))
    matched = folder / "matched"
    check("rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
          f"-Clink-arg={driver_obj}", f"-Clink-arg={support}", matched_source, "-o", matched)
    bins = {"native": native, "indexmap": crate / "target/release/indexmap",
            "matched": matched, "indexmap-sip": crate / "target/release/indexmap-sip"}
    with (folder / "driver.s").open("w") as output:
        check("objdump", "-dr", driver_obj, stdout=output)
    assert "bench_kernel" in (folder / "driver.s").read_text()
    return original, support, bins


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    original, support, bins = build(folder, args.compiler.resolve(), args.source.resolve())
    cpu = cpu_pin()
    samples, calls, floor = 15, 900_000, 20_000_000
    probe = folder / "peak-rss"
    check("cc", "-O2", Path(__file__).resolve().parents[1] / "peak_rss.c", "-o", probe)
    cpu_samples, rss_samples = [], []
    expected = f"{(calls // 2) * 133 + (calls % 2) * 57}\n"
    for trial in range(samples):
        order = tuple(bins) if trial % 2 == 0 else tuple(reversed(bins))
        row = {key: [run([bins[key]], n) for n in (0, calls)] for key in order}
        assert all([(v["status"], v["output"]) for v in pair] == [(0, "0\n"), (0, expected)]
                   for pair in row.values())
        cpu_samples.append(row)
        peak = {key: rss_probe(probe, [bins[key]], calls, timeout=120) for key in order}
        assert all(value["output"] == expected for value in peak.values())
        rss_samples.append(peak)
        save(folder / "raw-pairs.json", {"cpu": cpu_samples, "rss": rss_samples})
    times = {key: [row[key][1]["cpu_ns"] - row[key][0]["cpu_ns"] for row in cpu_samples]
             for key in bins}
    results = {}
    for key in bins:
        if key == "native":
            continue
        cpu_gate = (summarize([a / b for a, b in zip(times[key], times["native"])], .90, True)
                    if min(times[key] + times["native"]) >= floor
                    else {"verdict": "MEASUREMENT_UNRESOLVED"})
        rss_gate = summarize([row["native"]["peak_rss_kib"] / row[key]["peak_rss_kib"]
                              for row in rss_samples], 1.20, False)
        results[key] = {"cpu": cpu_gate, "rss": rss_gate}
    result = {"affinity": cpu, "samples": samples, "calls": calls, "cpu_floor_ns": floor,
              "candidate_sha256": sha(args.compiler), "source_sha256": sha(args.source),
              "original_elf_sha256": sha(original), "storage_sha256": sha(support),
              "elf_sha256": {key: sha(path) for key, path in bins.items()},
              "cpu": cpu_samples, "rss": rss_samples,
              "cpu_median_ns": {key: statistics.median(rows) for key, rows in times.items()},
              "metrics": results}
    save(folder / "results.json", result)
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
