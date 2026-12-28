/* Standalone lookup comparison. This is not a selectable product layout. */
#define _POSIX_C_SOURCE 200809L
#include "../src/backend/dict_support.h"

#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static uint64_t now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t)) abort();
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static uint64_t lookup(const PyrDict *d, size_t count, int mode) {
    uint64_t sum = 0, random = 93;
    for (uint64_t i = 0; i < 8000000; ++i) {
        random = random * UINT64_C(6364136223846793005) + 1;
        int64_t key = (int64_t)((random >> 32) % (count * 2)) * 23;
        if (mode) {
            int64_t row = pyr_native_dict_find(d, key);
            if (row >= 0) sum += d->entries[row].value;
        } else {
            for (size_t row = 0; row < count; ++row) {
                if (d->entries[row].key == key) {
                    sum += d->entries[row].value;
                    break;
                }
            }
        }
    }
    return sum;
}

int main(void) {
    size_t sizes[] = {1, 2, 4, 8, 16, 32, 64, 128};
    puts("entries,sample,linear_cpu_ns,hash_cpu_ns,linear_payload_bytes,hash_requested_bytes");
    for (size_t i = 0; i < sizeof(sizes) / sizeof(*sizes); ++i) {
        size_t count = sizes[i];
        PyrDict *d;
        if (pyr_native_dict_new(&d, count, 0)) abort();
        for (size_t j = 0; j < count; ++j) pyr_native_dict_fill(d, (int64_t)j * 23, j + 5);
        for (int sample = 0; sample < 7; ++sample) {
            uint64_t elapsed[2], sum[2];
            for (int step = 0; step < 2; ++step) {
                int mode = (step + sample) % 2;
                uint64_t start = now();
                sum[mode] = lookup(d, count, mode);
                elapsed[mode] = now() - start;
            }
            if (sum[0] != sum[1]) abort();
            printf("%zu,%d,%" PRIu64 ",%" PRIu64 ",%zu,%" PRIu64 "\n", count, sample,
                   elapsed[0], elapsed[1], count * sizeof(PyrDictEntry),
                   sizeof(PyrDict) + d->entry_cap * sizeof(PyrDictEntry)
                     + d->bucket_cap * sizeof(*d->buckets) + (d->entry_cap + 7) / 8);
        }
        pyr_native_dict_drop(d);
    }
}
