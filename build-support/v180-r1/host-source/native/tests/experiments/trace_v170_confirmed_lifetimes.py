"""Attribute costs on r5 cases whose original CPU confirmation failed."""
import argparse
from json import loads
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from benchmark import save
from confirm_v169_r12 import condition, environment_ok
from measure_v166_relative import read, sha

CASES = ("str-retained-return", "str-missing", "int-missing", "str-delete-reinsert", "int-growth-compact")
ALLOC_WRAPS = ("malloc", "calloc", "realloc", "free", "bench_missing")
STRING_WRAPS = ("pyr_native_strrecord_dict_find_parts", "pyr_native_strrecord_dict_find_static_parts",
                "pyr_native_ref_list_read_layout", "pyr_native_ref_owner_drop")


def established_failure(root, built, name):
    plan = read(root / "remaining-cpu-shards/plan.json")
    cpu = next(cpu for cpu, names in plan["shards"].items() if name in names)
    directory = root / "remaining-cpu-shards" / f"cpu-{cpu}"
    protocol_path = directory / "protocol.json"
    protocol = read(protocol_path)
    assert protocol["built_sha256"] == sha(root / "suite/built.json")
    assert protocol["cases"][name]["elfs"] == built["cases"][name]["elfs"]
    outcome = read(directory / "results.json")
    assert outcome["protocol_sha256"] == sha(protocol_path)
    row = outcome["cases"][name]
    assert any(arm["verdict"] == "PERFORMANCE_FAIL" for arm in row["cpu"].values())
    assert sha(directory / f"{name}.jsonl") == row["sha256"]
    return row["sha256"]


def checked(argv):
    completed = subprocess.run(argv, capture_output=True, text=True)
    if completed.returncode:
        raise RuntimeError(f"{argv!r}: {completed.stderr}")


def exact_edit(source, before, after):
    assert source.count(before) == 1, before
    return source.replace(before, after, 1)


def trace_objects(output, flags, is_string, memo):
    backend = HERE.parents[1] / "src/backend"
    kind = "strdict" if is_string else "dict"
    filename = backend / f"{kind}_support.c"
    original = filename.read_text()
    if is_string:
        code = exact_edit(original, "static uint64_t hash(DirectKey key) {",
                          "void pyr_trace_lifetime_hash(void);\n"
                          "void pyr_trace_lifetime_key_copy(uint64_t bytes);\n"
                          "static uint64_t hash(DirectKey key) {\n"
                          "    pyr_trace_lifetime_hash();")
        code = exact_edit(code, "        memcpy(owner, key.data, bytes);",
                          "        pyr_trace_lifetime_key_copy(bytes);\n"
                          "        memcpy(owner, key.data, bytes);")
        code += """
__attribute__((destructor)) static void write_storage_counters(void) {
    fprintf(stderr, "{\\"mutation_probe_steps\\":%lu,\\"tombstone_probes\\":%lu,\\"vacant_probes\\":%lu,"
                    "\\"compactions\\":%lu,\\"scanned_rows\\":%lu,\\"moved_rows\\":%lu,\\"moved_bytes\\":%lu,"
                    "\\"live_on_compaction\\":%lu,\\"dead_on_compaction\\":%lu,\\"scratch_allocations\\":%lu,"
                    "\\"rebuild_hashes\\":%lu,\\"rebuild_cache_hits\\":%lu}\\n",
            cpu_trace.probes, cpu_trace.tombstones, cpu_trace.vacant_probes,
            cpu_trace.compactions, cpu_trace.scanned_rows, cpu_trace.moved_rows, cpu_trace.moved_bytes,
            cpu_trace.live_on_compaction, cpu_trace.dead_on_compaction, cpu_trace.scratch_allocations,
            cpu_trace.rebuild_hashes, cpu_trace.rebuild_cache_hits);
}
"""
        defs = ["-DPYR_STRDICT_RECORD_VALUES", "-DPYR_STRREFDICT_TRACE_CPU"]
        if not memo:
            defs.append("-DPYR_STRDICT_NO_STATIC_HASH")
    else:
        code = exact_edit(original, "static uint64_t hash_key(int64_t key) {",
                          "void pyr_trace_lifetime_hash(void);\n"
                          "static uint64_t hash_key(int64_t key) {\n"
                          "    pyr_trace_lifetime_hash();")
        defs = ["-DPYR_DICT_RECORD_VALUES", "-DPYR_DICT_MEASURE"]
    source = output / f"traced-{kind}.c"
    source.write_text(code)
    library = output / f"traced-{kind}.o"
    checked([*flags, "-I", backend, *defs, "-DPYR_RECORD_DICT_MEASURE", "-c", source, "-o", library])
    wraps = output / "lifetime-wrappers.o"
    checked([*flags, "-I", backend, *(["-DPYR_V170_TRACE_STRING"] if is_string else []),
             "-c", HERE / "v170_lifetime_trace.c", "-o", wraps])
    return [library, wraps], sha(filename)


def trace(root, output, name, proof, cpu):
    directory = root / "suite" / name
    is_string = name.startswith("str-")
    is_missing = name.endswith("-missing")
    main = "diagnostic" if is_missing else "native"
    storage = "strrecord_dict" if is_string else "record_dict"
    metadata = read(directory / f"{main}.json")
    flags = ["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC", "-ffunction-sections"]
    output.mkdir()
    memo = metadata["native_string_record_dict_hash_memo"] if is_string else False
    modules, source_sha = trace_objects(output, flags, is_string, memo)
    keep = [file for file in sorted(directory.glob(f"{main}.*.o"))
            if file.name not in (f"{main}.{storage}.o", f"{main}.ref_list.o")]
    ref_source = HERE.parents[1] / "src/backend/ref_list_support.c"
    if (directory / f"{main}.ref_list.o").exists():
        ref_object = output / "ref_list_trace.o"
        checked([*flags, "-DPYR_TRACE_REF_ELEMENTS", "-c", ref_source, "-o", ref_object])
        modules.append(ref_object)
    object_path = directory / ("error.o" if is_missing else "native.o")
    driver = [directory / "driver.c"] if is_missing else []
    app = output / "instrumented"
    wrappers = (*ALLOC_WRAPS, *(STRING_WRAPS if is_string else ("pyr_native_record_dict_find",)),
                *(f"pyr_native_{storage}_{operation}" for operation in ("new", "set", "delete", "drop")))
    checked(["cc", "-O2", "-Wl,--gc-sections", *[f"-Wl,--wrap={fn}" for fn in wrappers],
             *driver, object_path, *keep, *modules, "-o", app])
    before = condition(cpu)
    trials = {}
    with tempfile.TemporaryDirectory(dir="/measure") as scratch:
        staged = Path(scratch) / "instrumented"
        staged.write_bytes(app.read_bytes())
        staged.chmod(0o755)
        assert sha(staged) == sha(app)
        for n in (0, 10_000):
            def run(path):
                return subprocess.run([path], input=f"{n}\n", capture_output=True, text=True, check=True)

            original, instrumented = run(directory / "native"), run(staged)
            assert original.stdout == instrumented.stdout and original.stderr == ""
            rows = [loads(line) for line in instrumented.stderr.splitlines()]
            trace_row = next(record for record in rows if "stages" in record)
            trials[n] = {"checksum": original.stdout.strip(), "phase_metrics": trace_row,
                         "storage_metrics": next((record for record in rows if "mutation_probe_steps" in record), {})}
    after = condition(cpu)
    assert environment_ok(before, after, cpu)
    report = {
        "classification": "exact generated-object trace; sampled times are inclusive and not a release figure",
        "name": name, "original_elf_sha256": sha(directory / "native"), "generated_object_sha256": sha(object_path),
        "instrumented_elf_sha256": sha(app), "runtime_source_sha256": source_sha,
        "confirmed_cpu_raw_sha256": proof, "before": before, "after": after, "inputs": trials,
    }
    save(output / "results.json", report)


def batched_lifecycle(root, output, name, proof, cpu):
    # Reuse the actual C support object. Timing each batch avoids per-call sampling cost.
    missing = name.endswith("-missing")
    is_string = name.startswith("str-")
    directory = root / "suite" / name
    main = "diagnostic" if missing else "native"
    storage = "strrecord_dict" if is_string else "record_dict"
    library = directory / f"{main}.{storage}.o"
    reinsert = name == "str-delete-reinsert"
    source = ("profile_v170_missing_table.c" if missing else
              "profile_v170_reinsert.c" if reinsert else "profile_v170_retained_lifecycle.c")
    variant = ["-DPYR_V170_TRACE_STRING"] if is_string and missing else []
    auxiliary = [directory / f"native.{module}.o" for module in ("ref_list", "list", "string")] if reinsert else []
    output.mkdir()
    fixture = output / "batched-lifecycle"
    checked(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-I", HERE.parents[1] / "src/backend",
             *variant, HERE / source, library, *auxiliary, "-o", fixture])
    before = condition(cpu)
    with tempfile.TemporaryDirectory(dir="/measure") as scratch:
        executable = Path(scratch) / fixture.name
        executable.write_bytes(fixture.read_bytes())
        executable.chmod(0o755)
        phase_data = subprocess.run([executable], capture_output=True, text=True, check=True).stdout
    after = condition(cpu)
    assert environment_ok(before, after, cpu)
    raw = output / "batched-lifecycle-samples.txt"
    raw.write_text(phase_data)
    phases = {}
    for line in phase_data.splitlines():
        _, phase, duration, _ = line.split()
        phases.setdefault(phase, []).append(int(duration))
    assert len(phases) == (5 if missing or reinsert else 9) and all(len(times) == 9 for times in phases.values())
    save(output / "results.json", {
        "classification": "independent phase batches using the original C table; not whole-program timings",
        "name": name, "confirmed_cpu_raw_sha256": proof,
        "original_elf_sha256": sha(directory / "native"),
        "operations_per_sample": 2048 * 64, "elf_sha256": sha(fixture),
        "runtime_object_sha256": sha(library), "samples_sha256": sha(raw),
        "auxiliary_objects": {path.name: sha(path) for path in auxiliary},
        "before": before, "after": after,
        "phase_median_ns": {phase: median(times) for phase, times in phases.items()},
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--case", choices=CASES, required=True)
    parser.add_argument("--cpu", type=int, required=True)
    parser.add_argument("--batched-only", action="store_true")
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    assert Path("/measure").is_mount()
    built = read(args.root / "suite/built.json")
    proof = established_failure(args.root, built, args.case)
    assert sha(args.root / "suite" / args.case / "native") == built["cases"][args.case]["elfs"]["native"]
    if args.batched_only:
        assert args.case in ("str-retained-return", "str-missing", "int-missing", "str-delete-reinsert")
        batched_lifecycle(args.root, args.output, args.case, proof, args.cpu)
    else:
        trace(args.root, args.output, args.case, proof, args.cpu)


if __name__ == "__main__":
    main()
