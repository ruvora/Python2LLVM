"""Trace the string-key work in the unchanged LLVM objects for two V170 cases."""
import argparse
import json
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_record_dict_ownership import sha


WRAPPERS = r"""
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

static size_t retains, releases, copied, finds, allocations;
void pyr_test_ref_copy(size_t count) { copied += count; }
void pyr_test_ref_retain(size_t count) { retains += count; }
void pyr_test_ref_release(size_t count) { releases += count; }
void pyr_test_ref_static_borrow(size_t count) { (void)count; }
void pyr_test_ref_move(size_t count) { (void)count; }
void pyr_test_ref_pop(size_t count) { (void)count; }

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void *__wrap_malloc(size_t bytes) {
    ++allocations;
    return __real_malloc(bytes);
}
void *__wrap_calloc(size_t count, size_t size) {
    ++allocations;
    return __real_calloc(count, size);
}
void *__wrap_realloc(void *old, size_t bytes) {
    ++allocations;
    return __real_realloc(old, bytes);
}

struct Dict;
int64_t __real_pyr_native_strrecord_dict_find_parts(
    const struct Dict *, const unsigned char *, uint64_t, uint64_t, uint64_t);

int64_t __wrap_pyr_native_strrecord_dict_find_parts(
    const struct Dict *dict, const unsigned char *data, uint64_t length, uint64_t width, uint64_t aux) {
    ++finds;
    return __real_pyr_native_strrecord_dict_find_parts(dict, data, length, width, aux);
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"retains\":%zu,\"releases\":%zu,\"copied_bytes\":%zu,\"lookups\":%zu,"
                    "\"allocations\":%zu}\n", retains, releases, copied, finds, allocations);
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    back = Path(__file__).resolve().parent.parent / "src/backend"
    report = {"suite_sha256": sha(args.suite / "built.json"), "cases": {}}
    args.output.mkdir()
    trace = args.output / "trace.c"
    trace.write_text(WRAPPERS)
    elements = args.output / "elements.o"
    subprocess.run(["cc", "-O2", "-ffunction-sections", "-DPYR_TRACE_REF_ELEMENTS",
                    "-DPYR_REF_ELEMENT_EXPORTS", "-c", back / "ref_list_support.c", "-o", elements], check=True)
    for name in ("str-sequential", "str-random"):
        folder = args.suite / name
        output = args.output / name
        objects = [file for file in sorted(folder.glob("native.*.o")) if file.name != "native.ref_list.o"]
        subprocess.run(["cc", "-pie", "-Wl,--gc-sections",
                        *[f"-Wl,--wrap={symbol}" for symbol in
                          ("pyr_native_strrecord_dict_find_parts", "malloc", "realloc", "calloc")],
                        folder / "native.o", *objects, elements, trace, "-o", output], check=True)
        rows = {}
        for n in (0, 4096):
            def run(path):
                return subprocess.run([path], input=f"{n}\n", capture_output=True, text=True, check=True)

            original, instrumented = run(folder / "native"), run(output)
            assert original.stdout == instrumented.stdout and original.stderr == ""
            rows[n] = json.loads(instrumented.stderr)
        delta = {field: after - rows[0][field] for field, after in rows[4096].items()}
        assert delta["lookups"] == 4096
        report["cases"][name] = {
            "original_sha256": sha(folder / "native"), "original_llvm_object_sha256": sha(folder / "native.o"),
            "instrumented_sha256": sha(output), "inputs": rows, "difference": delta,
        }
    save(args.output / "results.json", report)


if __name__ == "__main__":
    main()
