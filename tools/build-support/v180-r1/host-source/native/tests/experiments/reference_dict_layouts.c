// Isolate resident slot arrays and row access from string allocation and hashing.
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>

typedef struct {
    uint64_t identity, length, token;
} Key24;

typedef struct {
    uint64_t body, length, kind, extent, token;
} View40;

_Static_assert(sizeof(Key24) == 24 && sizeof(View40) == 40, "layout probe sizes");

static uint64_t cpu_ns(void) {
    struct timespec now;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &now) == 0);
    return (uint64_t)now.tv_sec * UINT64_C(1000000000) + (uint64_t)now.tv_nsec;
}

int main(int argc, char **argv) {
    assert(argc == 4);
    const size_t width = strtoul(argv[1], NULL, 10);
    const int separate = atoi(argv[2]);
    const size_t count = strtoul(argv[3], NULL, 10);
    assert(count && !(count & (count - 1)));
    assert(width == 8 || width == 16 || width == 24 || width == 40);
    const size_t key_stride = separate ? sizeof(Key24) : sizeof(Key24) + width;
    const size_t value_stride = separate ? width : key_stride;
    unsigned char *keys = malloc(count * key_stride);
    assert(keys);
    unsigned char *values = separate ? malloc(count * value_stride) : keys + sizeof(Key24);
    assert(values);
    View40 body[64];
    for (size_t i = 0; i < 64; ++i) body[i] = (View40){i, 1 + i, 9, 1 + i, 0};
    uint64_t start = cpu_ns();
    for (size_t i = 0; i < count; ++i) {
        Key24 key = {i, i % 64, 0};
        memcpy(keys + i * key_stride, &key, sizeof(key));
        const View40 *view = &body[i % 64];
        if (width == 40) {
            memcpy(values + i * value_stride, view, sizeof(*view));
        } else {
            // Model reference, reference + range, and pointer + owner + shape.
            uint64_t compact[3] = {(uintptr_t)view, 0, view->length << 5 | view->kind};
            memcpy(values + i * value_stride, compact, width);
        }
    }
    uint64_t build = cpu_ns() - start;
    uint64_t sums[2] = {0, 0};
    uint64_t elapsed[2];
    for (unsigned probe_value = 0; probe_value < 2; ++probe_value) {
        start = cpu_ns();
        uint64_t state = 17;
        for (size_t i = 0; i < count * 8; ++i) {
            state = state * UINT64_C(6364136223846793005) + 1;
            size_t row = (state >> 24) & (count - 1);
            Key24 key;
            memcpy(&key, keys + row * key_stride, sizeof(key));
            sums[probe_value] += key.identity + key.length;
            if (probe_value) {
                const unsigned char *slot = values + row * value_stride;
                uint64_t length;
                if (width == 40) {
                    memcpy(&length, slot + sizeof(uint64_t), sizeof(length));
                } else if (width == 24) {
                    memcpy(&length, slot + 2 * sizeof(uint64_t), sizeof(length));
                    length >>= 5;
                } else {
                    const View40 *view;
                    memcpy(&view, slot, sizeof(view));
                    length = view->length;
                }
                sums[probe_value] += length;
            }
        }
        elapsed[probe_value] = cpu_ns() - start;
    }
    struct rusage usage;
    assert(getrusage(RUSAGE_SELF, &usage) == 0);
    printf("{\"slot_bytes\":%zu,\"array_bytes\":%zu,\"build_ns\":%" PRIu64
           ",\"key_probe_ns\":%" PRIu64 ",\"value_probe_ns\":%" PRIu64
           ",\"rss_kib\":%ld,\"key_checksum\":%" PRIu64 ",\"value_checksum\":%" PRIu64 "}\n",
           width, count * (sizeof(Key24) + width), build, elapsed[0], elapsed[1],
           usage.ru_maxrss, sums[0], sums[1]);
    if (separate) free(values);
    free(keys);
}
