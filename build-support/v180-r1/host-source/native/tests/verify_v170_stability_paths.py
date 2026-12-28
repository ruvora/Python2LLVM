"""Check record-key TLS linking and allocation-free KeyError transfer."""
import argparse
import re
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_record_dict_ownership import sha
from record_list_contracts import RECORD


MISSING_PROBE = r"""
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

struct Dict;
static int missing;
static size_t blocked;

int64_t __real_pyr_native_strrecord_dict_find_parts(
    const struct Dict *, const unsigned char *, uint64_t, uint64_t, uint64_t);

int64_t __wrap_pyr_native_strrecord_dict_find_parts(
    const struct Dict *dict, const unsigned char *data, uint64_t length, uint64_t kind, uint64_t aux) {
    int64_t row = __real_pyr_native_strrecord_dict_find_parts(dict, data, length, kind, aux);
    missing |= row < 0;
    return row;
}

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void *__wrap_malloc(size_t bytes) {
    if (!missing) return __real_malloc(bytes);
    ++blocked;
    return NULL;
}
void *__wrap_calloc(size_t count, size_t bytes) {
    if (!missing) return __real_calloc(count, bytes);
    ++blocked;
    return NULL;
}
void *__wrap_realloc(void *previous, size_t bytes) {
    if (!missing) return __real_realloc(previous, bytes);
    ++blocked;
    return NULL;
}
__attribute__((destructor)) static void check(void) {
    fprintf(stderr, "probe: missing=%d allocation_attempts=%zu\n", missing, blocked);
    if (missing != 1 || blocked != 0) abort();
}
"""


def checked(argv):
    completed = subprocess.run(argv, capture_output=True, text=True)
    assert completed.returncode == 0, (argv, completed.stderr)
    return completed.stdout


def probe_missing(contracts, output):
    app = contracts / "local_dynamic_key_survives_unwind-O2"
    baseline = subprocess.run([app], capture_output=True, text=True)
    assert baseline.returncode == 1 and "KeyError: 'missingé'" in baseline.stderr
    probe = output / "probe.c"
    probe.write_text(MISSING_PROBE)
    instrumented = output / "missing-no-allocation"
    objects = sorted(file for file in contracts.glob(f"{app.name}.*.o") if not file.name.endswith(".asan.o"))
    checked(["cc", "-pie", "-Wl,--gc-sections", str(app) + ".o", *objects, probe,
             *[f"-Wl,--wrap={name}" for name in
               ("pyr_native_strrecord_dict_find_parts", "malloc", "calloc", "realloc")], "-o", instrumented])
    actual = subprocess.run([instrumented], capture_output=True, text=True)
    assert actual.returncode == baseline.returncode and actual.stdout == baseline.stdout
    assert actual.stderr == baseline.stderr + "probe: missing=1 allocation_attempts=0\n", actual
    return {"original_sha256": sha(app), "instrumented_sha256": sha(instrumented),
            "allocation_attempts": 0, "stderr": actual.stderr}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("contracts", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir()
    report = {"compiler_sha256": sha(args.compiler), "tls": {}}
    for name, a, b, expected in (
        ("short_branch", "short", "second", 0),
        ("ascii_63", "x" * 63, "z", 0),
        ("ascii_64", "x" * 64, "z", 3072),
        ("utf8_64", "é" * 32, "z", 3072),
    ):
        source = output / f"{name}.py"
        source.write_text(RECORD + f"""
def key(flag: bool) -> str:
    if flag:
        return {a!r}
    return {b!r}
def run(flag: bool) -> int:
    d: dict[str, Record] = {{}}
    d[{a!r}] = Record(3)
    d[{b!r}] = Record(5)
    return d[key(flag)].value
print(run(True))
print(run(False))
""", encoding="utf-8")
        elf = output / name
        checked([args.compiler, "build", source, "-O2", "-o", elf])
        assert checked([elf]) == "3\n5\n"
        program_headers = checked(["readelf", "-W", "-l", elf])
        match = re.search(r"^\s*TLS\s+\S+\s+\S+\s+\S+\s+\S+\s+(0x[0-9a-f]+)", program_headers, re.MULTILINE)
        count = int(match[1], 16) if match else 0
        assert count == expected, (name, count, expected)
        report["tls"][name] = {"bytes": count, "elf_sha256": sha(elf)}
    report["missing_key"] = probe_missing(args.contracts, output)
    save(output / "results.json", report)


if __name__ == "__main__":
    main()
