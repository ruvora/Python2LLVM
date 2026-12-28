"""Count record-table operations by relinking the normal generated object."""
import argparse
import json
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_record_dict_ownership import sha


COMMON = r"""
#include <stdint.h>
#include <stdio.h>
static uint64_t events[5], next_calls;
void pyr_record_dict_event(unsigned event) { ++events[event]; }
"""

INTEGER = r"""
#define PYR_DICT_RECORD_VALUES
#define PYR_DICT_MEASURE
#define PYR_RECORD_DICT_MEASURE
#include "dict_support.c"
uint64_t probes, steps, rebuilds, compactions, moved;
void pyr_dict_probe_steps(uint64_t count) { ++probes; steps += count; }
void pyr_dict_storage_change(int rehashed, int compacted, uint64_t bytes) {
    rebuilds += (unsigned)rehashed;
    compactions += (unsigned)compacted;
    moved += bytes;
}
int64_t __real_pyr_native_record_dict_next(const PyrDict *, int64_t);
int64_t __wrap_pyr_native_record_dict_next(const PyrDict *dict, int64_t row) {
    ++next_calls;
    return __real_pyr_native_record_dict_next(dict, row);
}
static void storage_report(void) {
    fprintf(stderr, ",\"probes\":%lu,\"probe_steps\":%lu,\"rebuilds\":%lu,"
                    "\"compactions\":%lu,\"moved_bytes\":%lu",
            probes, steps, rebuilds, compactions, moved);
}
"""

STRING = r"""
#define PYR_STRDICT_RECORD_VALUES
#define PYR_STRDICT_NO_STATIC_HASH
#define PYR_STRREFDICT_TRACE_CPU
#define PYR_RECORD_DICT_MEASURE
#include "strdict_support.c"
int64_t __real_pyr_native_strrecord_dict_next(const PyrStringDict *, int64_t);
int64_t __wrap_pyr_native_strrecord_dict_next(const PyrStringDict *dict, int64_t row) {
    ++next_calls;
    return __real_pyr_native_strrecord_dict_next(dict, row);
}
static void storage_report(void) {
    fprintf(stderr, ",\"probe_steps\":%lu,\"tombstones\":%lu,\"compactions\":%lu,"
                    "\"rehashed_keys\":%lu,\"reused_hashes\":%lu,\"moved_bytes\":%lu",
            cpu_trace.probes, cpu_trace.tombstones, cpu_trace.compactions,
            cpu_trace.rebuild_hashes, cpu_trace.rebuild_cache_hits, cpu_trace.moved_bytes);
}
"""

REPORT = r"""
__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"borrows\":%lu,\"moves\":%lu,\"retains\":%lu,\"releases\":%lu,"
                    "\"unique_frees\":%lu,\"sparse_next_calls\":%lu",
            events[0], events[1], events[2], events[3], events[4], next_calls);
    storage_report();
    fputs("}\n", stderr);
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir()
    backend = Path(__file__).resolve().parent.parent / "src/backend"
    for prefix, storage in (("int", INTEGER), ("str", STRING)):
        code = args.output / f"{prefix}.c"
        code.write_text(COMMON + storage + REPORT)
        subprocess.run(["cc", "-O2", "-ffunction-sections", "-I", backend, "-c", code,
                        "-o", args.output / f"{prefix}.o"], check=True)
    report = {"suite_sha256": sha(args.suite / "built.json"), "cases": {}}
    for name in ("int-alias-iterate", "str-alias-iterate", "int-growth-compact", "str-delete-reinsert",
                 "str-retained-return", "str-repeated-share"):
        folder = args.suite / name
        prefix = name.split("-")[0]
        storage = "record_dict" if prefix == "int" else "strrecord_dict"
        app = args.output / name
        objects = [p for p in sorted(folder.glob("native.*.o")) if p.name != f"native.{storage}.o"]
        subprocess.run(["cc", "-pie", "-Wl,--gc-sections", f"-Wl,--wrap=pyr_native_{storage}_next",
                        folder / "native.o", *objects, args.output / f"{prefix}.o", "-o", app], check=True)
        rows = {}
        for n in (0, 10_000):
            def run(path):
                return subprocess.run([path], input=f"{n}\n", capture_output=True, text=True, check=True)

            original, instrumented = run(folder / "native"), run(app)
            assert original.stdout == instrumented.stdout and original.stderr == ""
            rows[n] = json.loads(instrumented.stderr)
        report["cases"][name] = {
            "native_sha256": sha(folder / "native"), "generated_object_sha256": sha(folder / "native.o"),
            "instrumented_sha256": sha(app), "inputs": rows,
            "difference": {key: value - rows[0][key] for key, value in rows[10_000].items()},
        }
    save(args.output / "results.json", report)


if __name__ == "__main__":
    main()
