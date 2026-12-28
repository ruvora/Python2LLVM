// Measure selected C storage phases with the same key set and live table.
#define PYR_STRDICT_REFERENCE_VALUES
#include "../../src/backend/strdict_support.c"

#include <assert.h>
#include <inttypes.h>
#include <time.h>

typedef struct {
    PyrKeyView key;
    DirectKey direct;
    uint64_t code;
    uint64_t row;
} Probe;

static uint64_t cpu_ns(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts) == 0);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static __attribute__((noinline)) uint64_t raw_hash(const Probe *probe) {
    return hash(probe->direct);
}

static __attribute__((noinline)) uint64_t cached_hash(const Probe *probe) {
    return hash_static(probe->direct, 0);
}

static __attribute__((noinline)) int64_t find_with_hash(const PyrStringDict *dict, const Probe *probe) {
    return search(dict, probe->direct, probe->code).row;
}

static __attribute__((noinline)) uint64_t read_value(const PyrStringDict *dict,
                                                    uint64_t row, int borrow) {
    PyrKeyView out;
    assert(!pyr_native_strrefdict_value(&out, dict, row, (uint64_t)borrow));
    if (out.owner) pyr_native_ref_owner_drop(out.owner);
    return out.length;
}

int main(void) {
    static const unsigned char letters[] =
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_+0123";
    const PyrKeyView input = {letters, 4, ASCII, 4, NULL};
    enum { keys = 64, repetitions = 4000000 };
    Probe probes[keys];
    PyrStringDict *dict;
    assert(!pyr_native_strdict_new(&dict, keys, 0));
    for (uint64_t i = 0; i < keys; ++i) {
        PyrKeyView key = {letters + i, 4, ASCII, 4, NULL};
        assert(!pyr_native_strdict_set(dict, &key, &input, PYR_STRDICT_PROGRAM_STATIC, 0, NULL, NULL));
        DirectKey decoded = direct(&key);
        probes[i] = (Probe){key, decoded, hash(decoded), i};
    }

    uint64_t hashes = 0, memo = 0, rows = 0, lookup = 0, borrowed = 0, owned = 0;
    uint64_t start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) hashes += raw_hash(&probes[i % keys]);
    uint64_t hash_ns = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) memo += cached_hash(&probes[i % keys]);
    uint64_t cached_ns = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) rows += (uint64_t)find_with_hash(dict, &probes[i % keys]);
    uint64_t probe_ns = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) {
        const PyrKeyView *key = &probes[i % keys].key;
        lookup += (uint64_t)pyr_native_strdict_find_static_parts(dict, key->data, key->length,
                                                                 key->kind, key->auxiliary);
    }
    uint64_t lookup_ns = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) borrowed += read_value(dict, probes[i % keys].row, 1);
    uint64_t borrow_ns = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) owned += read_value(dict, probes[i % keys].row, 0);
    uint64_t own_ns = cpu_ns() - start;
    assert(hashes == memo && rows == lookup && borrowed == owned && owned == 4 * repetitions);
    printf("{\"work_per_phase\":%u,\"hash_ns\":%" PRIu64 ",\"cached_hash_ns\":%" PRIu64
           ",\"prehashed_probe_ns\":%" PRIu64 ",\"cached_lookup_ns\":%" PRIu64
           ",\"borrow_value_ns\":%" PRIu64 ",\"own_and_drop_value_ns\":%" PRIu64 "}\n",
           repetitions, hash_ns, cached_ns, probe_ns, lookup_ns, borrow_ns, own_ns);
    pyr_native_strdict_drop(dict);
}
