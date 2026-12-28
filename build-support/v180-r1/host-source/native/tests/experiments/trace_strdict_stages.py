"""Count storage stages in separately instrumented versions of the measured ELF."""

import argparse
import json
from pathlib import Path
import subprocess


COUNTERS = r"""
static uint64_t calls, hits, probes, comparisons, key_hashes, hash_bytes;
static uint64_t deletes, moved, key_copies, key_copy_bytes;
static uint64_t rehashes, rebuild_hashes, compactions, moved_row_bytes;
static uint64_t rebuild_cpu_ns;

static uint64_t cpu_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

__attribute__((destructor)) static void print_counters(void) {
    fprintf(stderr, "{\"set\":%" PRIu64 ",\"set_hits\":%" PRIu64 ",\"delete\":%" PRIu64
            ",\"hashes\":%" PRIu64 ",\"input_bytes_hashed\":%" PRIu64 ",\"probes\":%" PRIu64
            ",\"comparisons\":%" PRIu64 ",\"moved\":%" PRIu64 ",\"copied_keys\":%" PRIu64
            ",\"key_copy_bytes\":%" PRIu64 ",\"rehashes\":%" PRIu64
            ",\"compactions\":%" PRIu64 ",\"rebuild_hashes\":%" PRIu64
            ",\"moved_row_bytes\":%" PRIu64 ",\"rebuild_cpu_ns\":%" PRIu64 "}\n",
            calls, hits, deletes, key_hashes, hash_bytes, probes, comparisons, moved, key_copies,
            key_copy_bytes, rehashes, compactions, rebuild_hashes, moved_row_bytes, rebuild_cpu_ns);
}
"""


def once(source, before, after):
    if source.count(before) != 1:
        raise ValueError(f"missing or ambiguous instrumentation point: {before}")
    return source.replace(before, after)


def instrument(source):
    changes = (
        ("#include <errno.h>", "#include <errno.h>\n#include <inttypes.h>\n#include <time.h>"),
        ("static uint64_t seed[2];", COUNTERS + "\nstatic uint64_t seed[2];"),
        ("static uint64_t hash(DirectKey key) {",
         "static uint64_t hash(DirectKey key) {\n    ++key_hashes; hash_bytes += direct_bytes(key);"),
        ("static int equal(DirectKey a, DirectKey b) {",
         "static int equal(DirectKey a, DirectKey b) {\n    ++comparisons;"),
        ("uint32_t tag = dict->buckets[i];", "++probes; uint32_t tag = dict->buckets[i];"),
        ("static int reserve(PyrStringDict *dict, uint64_t additional, int compact, int rehash) {",
         "static int reserve(PyrStringDict *dict, uint64_t additional, int compact, int rehash) {"
         "\n    uint64_t start = cpu_ns();"),
        ("next.entries[next.entry_len] = dict->entries[i];",
         "moved_row_bytes += sizeof(*next.entries); next.entries[next.entry_len] = dict->entries[i];"),
        ("memcpy(next.entries, dict->entries, dict->entry_len * sizeof(*next.entries));",
         "moved_row_bytes += dict->entry_len * sizeof(*next.entries);"
         "\n            memcpy(next.entries, dict->entries, dict->entry_len * sizeof(*next.entries));"),
        ("/* Prepared rows have no drop rights until publication. */",
         "rehashes += replace_buckets; compactions += compact; rebuild_cpu_ns += cpu_ns() - start;"
         "\n    /* Prepared rows have no drop rights until publication. */"),
        ("memcpy(owner, key.data, bytes);", "++key_copies; key_copy_bytes += bytes; memcpy(owner, key.data, bytes);"),
        ("if (moving) *move = NULL;", "if (moving) { ++moved; *move = NULL; }"),
        ("dict->entries[found.row].value = value;", "++hits; dict->entries[found.row].value = value;"),
        ("int pyr_native_strdict_delete(PyrStringDict *dict, const PyrKeyView *view) {",
         "int pyr_native_strdict_delete(PyrStringDict *dict, const PyrKeyView *view) {\n    ++deletes;"),
    )
    for before, after in changes:
        source = once(source, before, after)
    empty_first = "if (!dict->buckets[i]) return (Search){i, -1};"
    if empty_first in source:
        source = once(source, empty_first,
                      "if (!dict->buckets[i]) { ++probes; return (Search){i, -1}; }")
    if "uint64_t code = hashes ? hashes[row]" in source:
        source = once(source, "uint64_t code = hashes ? hashes[row]",
                      "rebuild_hashes += !hashes; uint64_t code = hashes ? hashes[row]")
    else:
        source = once(source, "uint64_t code = hash(stored(&dict->entries[row]));",
                      "++rebuild_hashes; uint64_t code = hash(stored(&dict->entries[row]));")
    return once(
        source, "uint64_t static_key, void **move) {\n    DirectKey key = direct(view);",
        "uint64_t static_key, void **move) {\n    ++calls; DirectKey key = direct(view);")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bench", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--support", type=Path)
    parser.add_argument("--iterations", type=int, default=4096)
    parser.add_argument("--case", action="append")
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    backend = Path(__file__).resolve().parents[2] / "src/backend"
    repo = backend.parents[1]
    source = args.support or backend / "strdict_support.c"
    traced = out / "support.c"
    traced.write_text(instrument(source.read_text()))
    support = out / "support.o"
    allocator = out / "allocator.o"
    subprocess.run(["cc", "-std=c11", "-O2", "-fPIC", "-I", backend, "-c", traced, "-o", support], check=True)
    subprocess.run(["cc", "-O2", "-c", repo / "tests/experiments/strdict_allocator_trace.c",
                    "-o", allocator], check=True)
    flags = ["malloc", "calloc", "free", "memcpy", "pyr_native_strdict_set",
             "pyr_native_strdict_retain", "pyr_native_strdict_release", "pyr_native_strdict_drop"]
    result = {}
    for case in args.case or ("short-keys", "duplicate", "delete-reinsert", "rehash"):
        name = out / case
        binary = args.bench / case
        subprocess.run(["cc", "-no-pie", f"{binary}.o", *args.bench.glob(f"{case}.string.o"),
                        support, allocator, *(f"-Wl,--wrap={flag}" for flag in flags),
                        "-o", name], check=True)
        inp = f"{args.iterations}\n"
        reference = subprocess.run([binary], input=inp, capture_output=True, text=True, check=True)
        measured = subprocess.run([name], input=inp, capture_output=True, text=True, check=True)
        assert reference.stdout == measured.stdout
        counts = {}
        for line in measured.stderr.splitlines():
            counts.update(json.loads(line))
        assert counts["live_at_exit"] == 0
        result[case] = counts
    (out / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
