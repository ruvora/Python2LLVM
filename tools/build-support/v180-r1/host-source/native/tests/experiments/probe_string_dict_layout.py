"""Independent storage-cost comparison for 32B, 40B, 48B, and 56B string rows."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess


DRIVER = """
#define _POSIX_C_SOURCE 200809L
#include "strdict_support.h"
#include <assert.h>
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <time.h>

static unsigned seed;
extern uint64_t probe_reserves, probe_reserve_time, probe_rebuild_hashes;
ssize_t __wrap_getrandom(void *out, size_t size, unsigned flags) {
    assert(!flags);
    for (size_t i = 0; i < size; ++i) ((unsigned char *)out)[i] = (unsigned char)(13 * i + seed);
    return (ssize_t)size;
}

static uint64_t cpu(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &time) == 0);
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + time.tv_nsec;
}

static PyrKeyView bytes(unsigned char *data, unsigned width, uint64_t ordinal) {
    memset(data, 'q', width);
    for (unsigned k = 0; k < 8; ++k) data[k] = (unsigned char)('A' + ((ordinal >> (4*k)) & 15));
    return (PyrKeyView){data, width, 16, width, NULL};
}

int main(int argc, char **argv) {
    assert(argc == 3);
    unsigned width = (unsigned)atoi(argv[1]);
    seed = (unsigned)atoi(argv[2]);
    unsigned char data[256];
    assert(width >= 8 && width <= sizeof(data));
    uint64_t n = width <= 16 ? 350000 : 45000;
    PyrStringDict *dict;
    assert(pyr_native_strdict_new(&dict, 0, 0) == 0);
    uint64_t a = cpu();
    for (uint64_t i = 0; i < n; ++i) {
        PyrKeyView view = bytes(data, width, i);
        assert(pyr_native_strdict_set(dict, &view, i, 0, NULL) == 0);
    }
    uint64_t b = cpu(), sum = 0;
    for (uint64_t i = 0; i < n * 10; ++i) {
        uint64_t value = (i * 32251 + 9) % n;
        PyrKeyView view = bytes(data, width, value);
        int64_t row = pyr_native_strdict_find(dict, &view);
        assert(row >= 0 && dict->entries[row].value == value);
        sum += dict->entries[row].value;
    }
    assert(sum != 0);
    uint64_t c = cpu();
    uint64_t heap = dict->entry_cap * sizeof(PyrStoredStringEntry) + (dict->entry_cap + 7) / 8 + 1
       + dict->bucket_cap * sizeof(uint32_t) + dict->len * width + sizeof(*dict);
    struct rusage usage;
    assert(getrusage(RUSAGE_SELF, &usage) == 0);
    printf("%zu %" PRIu64 " %" PRIu64 " %" PRIu64 " %ld %" PRIu64 " %" PRIu64 " %" PRIu64 "\\n",
           sizeof(PyrStoredStringEntry), b-a, c-b, heap, usage.ru_maxrss,
           probe_reserves, probe_reserve_time, probe_rebuild_hashes);
    pyr_native_strdict_drop(dict);
}
"""


def unique(source, old, new):
    assert source.count(old) == 1, old
    return source.replace(old, new)


def count_rebuilds(source):
    source = unique(source, "#include <errno.h>", """
#include <errno.h>
#include <time.h>
uint64_t probe_reserves, probe_reserve_time, probe_rebuild_hashes;
static uint64_t probe_cpu(void) {
    struct timespec t;
    clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}
""")
    source = unique(source, "int compact, int rehash) {",
                    "int compact, int rehash) {\n    uint64_t start = probe_cpu();")
    source = unique(source, "/* Prepared rows have no drop rights until publication. */",
                    "++probe_reserves; probe_reserve_time += probe_cpu() - start;\n"
                    "    /* Prepared rows have no drop rights until publication. */")
    return source.replace("uint64_t code = hashes ? hashes[row] : hash(stored(&dict->entries[row]));",
                          "probe_rebuild_hashes += !hashes;\n"
                          "    uint64_t code = hashes ? hashes[row] : hash(stored(&dict->entries[row]));")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--only-fingerprint", action="store_true")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2] / "src/backend"
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    (output / "probe.c").write_text(DRIVER)
    text = (root / "strdict_support.c").read_text()
    entry = (root / "strdict_support.h").read_text()
    variants = {"direct32": (32, "", False), "cached40": (40, "", True),
                "carrier48_footprint": (48, "unsigned char padding[16];", False),
                "carrier56_cached_footprint": (56, "unsigned char padding[16];", True),
                "direct32_fingerprint": (32, "", False), "direct32_sidecar": (32, "", False)}
    if args.only_fingerprint:
        variants = {name: variants[name] for name in ("direct32", "direct32_fingerprint")}
    for name, (size, padding, cached) in variants.items():
        folder = output / name
        folder.mkdir(exist_ok=True)
        tail = ("uint64_t hash_code;" if cached else "") + padding
        layout = unique(entry, "uint64_t value;\n} PyrStoredStringEntry;",
                        f"uint64_t value;\n    {tail}\n}} PyrStoredStringEntry;")
        impl = unique(text, "sizeof(PyrStoredStringEntry) == 32", f"sizeof(PyrStoredStringEntry) == {size}")
        if cached:
            impl = unique(impl, "equal(stored(&dict->entries[tag - 1]), key)",
                          "dict->entries[tag - 1].hash_code == hash_code && equal(stored(&dict->entries[tag - 1]), key)")
            impl = unique(impl, "hash(stored(&dict->entries[row]))", "dict->entries[row].hash_code")
            impl = unique(impl, "key.width, owner, value};", "key.width, owner, value, code};")
        driver = output / "probe.c"
        creation = DRIVER
        flag = "-DPYR_STRDICT_FINGERPRINT_MIN=UINT64_MAX"
        cache = "-DPYR_STRDICT_CACHE_MODE=0"
        if name == "direct32_fingerprint":
            flag = "-DPYR_STRDICT_FINGERPRINT_MIN=0"
            creation = unique(creation, "dict->bucket_cap * sizeof(uint32_t)",
                              "dict->bucket_cap * (sizeof(uint32_t) + 1)")
        if name == "direct32_sidecar":
            cache = "-DPYR_STRDICT_CACHE_MODE=2"
            creation = unique(creation, "(dict->entry_cap + 7) / 8 + 1",
                              "(((dict->entry_cap + 7) / 8 + 8) & ~UINT64_C(7))"
                              " + dict->entry_cap * sizeof(uint64_t)")
        if creation != DRIVER:
            driver = folder / "probe.c"
            driver.write_text(creation)
        (folder / "strdict_support.h").write_text(layout)
        (folder / "strdict_support.c").write_text(count_rebuilds(impl))
        subprocess.run(["cc", "-std=c11", "-O2", flag, cache, "-I", folder, "-I", root,
                        driver, folder / "strdict_support.c", "-Wl,--wrap=getrandom",
                        "-o", folder / "probe"], check=True)
    evidence = {}
    for width in (12, 192):
        evidence[str(width)] = {}
        for name in variants:
            samples = [list(map(int, subprocess.check_output([output / name / "probe", str(width), str(seed)]).split()))
                       for seed in (0, 31, 111, 181, 233)]
            fields = ("entry_bytes", "insertion_cpu_ns", "lookup_cpu_ns", "requested_bytes", "max_rss_kib",
                      "reserve_calls", "reserve_cpu_ns", "rebuild_hashes")
            evidence[str(width)][name] = {"samples": samples,
                                         **{field: median(row[i] for row in samples) for i, field in enumerate(fields)}}
    (output / "results.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence, indent=2))


if __name__ == "__main__":
    main()
