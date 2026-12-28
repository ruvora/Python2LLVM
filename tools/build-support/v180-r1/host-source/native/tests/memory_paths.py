"""Check real native object allocations without counting libc's internal allocations."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
from textwrap import dedent


WRAPPER = r"""
#include <errno.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>

static size_t attempts, allocated, released, live, peak, bytes, fail_at;
static size_t retains, shared_releases;
static void *owned[256];
static size_t usable[256], live_bytes, peak_bytes, total_bytes;
static size_t requested[256], live_requested, peak_requested;
static size_t copy_reads, copy_writes;

void pyr_test_count_retain(void) { retains++; }
void pyr_test_count_release(void) { shared_releases++; }
void pyr_test_copy_bytes(size_t reads, size_t writes) { copy_reads += reads; copy_writes += writes; }

__attribute__((constructor)) static void configure(void) {
    const char *failure = getenv("PYR_TEST_FAIL_AT");
    if (failure) fail_at = strtoul(failure, NULL, 10);
}

void *__real_malloc(size_t size);
void __real_free(void *pointer);

void *__wrap_malloc(size_t size) {
    if (++attempts == fail_at) {
        errno = ENOMEM;
        return NULL;
    }
    void *pointer = __real_malloc(size);
    if (pointer) {
        size_t slot = 0;
        while (slot < sizeof owned / sizeof *owned && owned[slot]) slot++;
        if (slot == sizeof owned / sizeof *owned) abort();
        owned[slot] = pointer;
        requested[slot] = size;
        live_requested += size;
        if (live_requested > peak_requested) peak_requested = live_requested;
        usable[slot] = malloc_usable_size(pointer);
        total_bytes += usable[slot];
        live_bytes += usable[slot];
        if (live_bytes > peak_bytes) peak_bytes = live_bytes;
        allocated++;
        bytes += size;
        if (++live > peak) peak = live;
    }
    return pointer;
}

void __wrap_free(void *pointer) {
    if (pointer) {
        for (size_t slot = 0; slot < sizeof owned / sizeof *owned; slot++) {
            if (owned[slot] == pointer) {
                owned[slot] = NULL;
                live_requested -= requested[slot];
                live_bytes -= usable[slot];
                live--;
                released++;
                break;
            }
        }
    }
    __real_free(pointer);
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "memory %zu %zu %zu %zu %zu %zu\n",
            attempts, allocated, released, live, peak, bytes);
    fprintf(stderr, "references %zu %zu\n", retains, shared_releases);
    fprintf(stderr, "usable %zu %zu %zu\n", live_bytes, peak_bytes, total_bytes);
    fprintf(stderr, "requested %zu %zu\n", live_requested, peak_requested);
    fprintf(stderr, "copied %zu %zu\n", copy_reads, copy_writes);
}
"""

CLASS = dedent("""\
    class Cell:
        value: int
        def __init__(self, value: int) -> None:
            self.value = value
    """)

FACTORIES = dedent("""\
    def make(value: int) -> Cell:
        return Cell(value)
    def borrow(value: Cell) -> Cell:
        return value
    def select(first: bool) -> Cell:
        a = Cell(1)
        print(100)
        b = Cell(2)
        if first:
            return a
        return b
    """)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    options.output.mkdir(parents=True, exist_ok=True)
    wrapper = options.output / "memory-wrapper.c"
    wrapper.write_text(WRAPPER)
    cases = {
        "caller-slot": ("value = borrow(make(7))\nprint(value.value)\n", "", [
            (0, 0, "7\n", "", (0, 0, 0, 0, 0, 0)),
        ]),
        "owned": ("value = borrow(select(True))\nprint(value.value)\n", "", [
            (0, 0, "100\n1\n", "", (2, 2, 2, 0, 2, 16)),
            (1, 1, "", "MemoryError", (1, 0, 0, 0, 0, 0)),
            (2, 1, "100\n", "MemoryError", (2, 1, 1, 0, 1, 8)),
        ]),
        "owned-arithmetic-error": ("value = select(False)\nprint(value.value // int(input()))\n", "0\n", [
            (0, 1, "100\n", "ZeroDivision", (2, 2, 2, 0, 2, 16)),
        ]),
        "shared": (dedent("""\
            last = make(-1)
            held = last
            for i in range(int(input())):
                current = borrow(make(i))
                held = last
                last = current
            print(held.value)
            print(last.value)
            """), "3\n", [
            (0, 0, "1\n2\n", "", (4, 4, 4, 0, 4, 64)),
            (3, 1, "", "MemoryError", (3, 2, 2, 0, 2, 32)),
        ]),
    }
    report = []
    for name, (body, data, expected) in cases.items():
        source = options.output / f"{name}.py"
        source.write_text(CLASS + FACTORIES + body)
        for mode in ["-O0", "-O2"]:
            artifact = options.output / f"{name}{mode}"
            subprocess.run([options.compiler.resolve(), "build", source, mode, "-o", artifact], check=True)
            ir = Path(f"{artifact}.ll").read_text()
            assert ("@malloc" in ir) == (name != "caller-slot"), name
            assert ("@pyr_native_retain" in ir) == (name == "shared"), name
            assert "pyr_v1_" not in ir, name
            if name.startswith("owned") and mode == "-O2":
                # Allocator-call elimination is allowed. Count real calls on the unoptimized path.
                continue
            measured = options.output / f"{name}{mode}-measured"
            obj = Path(f"{artifact}.o")
            if name == "shared" and mode == "-O0":
                source_ir = options.output / f"{name}-traced.ll"
                obj = source_ir.with_suffix(".o")
                for op in ("retain", "release"):
                    block = r"entry:\n" if op == "retain" else r"entry:\n[^}]*?^decrement:[^\n]*\n"
                    ir, count = re.subn(rf"(^define internal void @pyr_native_{op}\([^\n]+\) \{{\n{block})",
                                        rf"\g<1>  call void @pyr_test_count_{op}()\n", ir, flags=re.MULTILINE)
                    assert count == 1, op
                    ir += f"\ndeclare void @pyr_test_count_{op}()\n"
                source_ir.write_text(ir)
                subprocess.run(["llc-19", "-O0", "-filetype=obj", source_ir, "-o", obj], check=True)
            subprocess.run(["cc", "-no-pie", obj, wrapper,
                            "-Wl,--wrap=malloc,--wrap=free", "-o", measured], check=True)
            for fail_at, status, stdout, reason, counts in expected:
                process = subprocess.run([measured.resolve()], input=data, capture_output=True,
                                         env=dict(os.environ, PYR_TEST_FAIL_AT=str(fail_at)), text=True)
                assert (process.returncode, process.stdout) == (status, stdout), (name, process)
                assert reason in process.stderr, (name, process.stderr)
                observed = next(line for line in process.stderr.splitlines() if line.startswith("memory "))
                counters = tuple(map(int, observed.split()[1:]))
                assert counters == counts, (name, fail_at, counters, counts)
                references = next(line for line in process.stderr.splitlines() if line.startswith("references "))
                ref_counts = tuple(map(int, references.split()[1:]))
                if name == "shared" and mode == "-O0":
                    assert min(ref_counts) > 0, (name, fail_at, ref_counts)
                report.append(dict(case=name, mode=mode, fail_at=fail_at, status=status, counters=counters,
                                   reference_operations=ref_counts if mode == "-O0" else None))
    (options.output / "counts.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"{len(report)} real allocator and cleanup checks passed")


if __name__ == "__main__":
    main()
