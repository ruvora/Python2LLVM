/* Product C table replay. The build selects the slot codec at compile time. */
#define _POSIX_C_SOURCE 200809L
#define PYR_STRDICT_REFERENCE_VALUES
#include "strdict_support.h"
#include "string_owner.h"
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <time.h>

static const unsigned char value_bytes[] = "fixture";
static const PyrKeyView static_value = {value_bytes, 7, 9, 7, NULL};

static PyrKeyView key_at(uint64_t key, unsigned char out[8]) {
    for (unsigned i = 0; i < 8; ++i)
        out[i] = (unsigned char)('A' + ((key >> (4 * i)) & 15));
    return (PyrKeyView){out, 8, 9, 8, NULL};
}

static uint64_t cpu_ns(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts) == 0);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static void put(PyrStringDict *dict, uint64_t i, int mode, const PyrKeyView *shared) {
    unsigned char bytes[8];
    PyrKeyView key = key_at(i, bytes);
    if (mode == 1) {
        /* A temporary view has no owner and must be materialized into the slot. */
        unsigned char text[8];
        PyrKeyView value = key_at(i + 1, text);
        assert(!pyr_native_strdict_set(dict, &key, &value, 0, 0, NULL, NULL));
    } else {
        const PyrKeyView *value = mode == 2 ? shared : &static_value;
        assert(!pyr_native_strdict_set(dict, &key, value, 0, mode == 0, NULL, NULL));
    }
}

int main(int argc, char **argv) {
    assert(argc == 3);
    uint64_t count = strtoull(argv[1], NULL, 10);
    int mode = atoi(argv[2]);
    assert(count && !(count & (count - 1)) && mode >= 0 && mode <= 2);
    PyrStringDict *dict = NULL;
    PyrKeyView shared = {0};
    assert(!pyr_native_strdict_new(&dict, 0, 0));
    if (mode == 2) assert(!pyr_native_ref_acquire(&shared, &static_value, 0));
    uint64_t start = cpu_ns(), moved = 0, allocations = 0;
    for (uint64_t i = 0; i < count; ++i) {
        uintptr_t before = (uintptr_t)dict->entries;
        put(dict, i, mode, &shared);
        if (before != (uintptr_t)dict->entries) {
            moved += i * sizeof(*dict->entries);
            ++allocations;
        }
    }
    uint64_t growth = cpu_ns() - start;
    uint64_t entry_cap = dict->entry_cap, bucket_cap = dict->bucket_cap;
    start = cpu_ns();
    uint64_t result = 0;
    for (uint64_t i = 0; i < count * 3; ++i) {
        unsigned char data[8];
        uint64_t index = (i * 3253) & (count - 1);
        PyrKeyView key = key_at(index, data), value;
        int64_t row = pyr_native_strdict_find(dict, &key);
        assert(row >= 0 && !pyr_native_strrefdict_value(&value, dict, (uint64_t)row, 1));
        result += value.length;
    }
    uint64_t lookup = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < count; ++i) put(dict, i, mode, &shared);
    uint64_t update = cpu_ns() - start;
    start = cpu_ns();
    for (uint64_t i = 0; i < count / 2; ++i) {
        unsigned char data[8];
        PyrKeyView key = key_at(i, data);
        assert(!pyr_native_strdict_delete(dict, &key));
    }
    uintptr_t before = (uintptr_t)dict->entries;
    put(dict, count, mode, &shared);
    assert(dict->entry_len == count / 2 + 1);
    if (before != (uintptr_t)dict->entries) {
        moved += (count / 2) * sizeof(*dict->entries);
        ++allocations;
    }
    uint64_t compact = cpu_ns() - start;
    struct rusage usage;
    assert(!getrusage(RUSAGE_SELF, &usage));
    printf("{\"elements\":%" PRIu64 ",\"entry_bytes\":%zu,\"entry_capacity\":%" PRIu64
           ",\"bucket_capacity\":%" PRIu64 ",\"row_allocations\":%" PRIu64
           ",\"relocated_row_bytes\":%" PRIu64 ",\"growth_ns\":%" PRIu64
           ",\"lookup_ns\":%" PRIu64 ",\"replace_ns\":%" PRIu64
           ",\"delete_compact_ns\":%" PRIu64 ",\"checksum\":%" PRIu64 ",\"peak_rss_kib\":%ld}\n",
           count, sizeof(*dict->entries), entry_cap, bucket_cap, allocations, moved,
           growth, lookup, update, compact, result, usage.ru_maxrss);
    pyr_native_strdict_drop(dict);
    if (shared.owner) pyr_native_ref_owner_drop(shared.owner);
}
