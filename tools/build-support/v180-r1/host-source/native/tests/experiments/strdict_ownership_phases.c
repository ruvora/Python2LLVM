/* CPU probes of the carrier ABI and of key capture with separately linked storage. */
#define _POSIX_C_SOURCE 200809L
#include "../../src/backend/strdict_support.h"
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { OPERATIONS = 500000 };

static uint64_t cpu_ns(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static uint64_t carrier(const PyrKeyView *view) { return view->length + view->data[0]; }
static uint64_t direct(const unsigned char *data, uint64_t points, uint64_t kind, uint64_t auxiliary) {
    (void)kind;
    (void)auxiliary;
    return points + data[0];
}

static uint64_t (*volatile call_carrier)(const PyrKeyView *) = carrier;
static uint64_t (*volatile call_direct)(const unsigned char *, uint64_t, uint64_t, uint64_t) = direct;

static uint64_t time_abi(PyrKeyView key, int parts) {
    uint64_t sum = 0;
    uint64_t start = cpu_ns();
    for (unsigned i = 0; i < OPERATIONS; ++i) {
        uint64_t width = key.length - (i & 1);
        if (parts) sum += call_direct(key.data, width, key.kind, width);
        else {
            PyrKeyView view = {key.data, width, key.kind, width, NULL};
            sum += call_carrier(&view);
        }
    }
    uint64_t elapsed = cpu_ns() - start;
    assert(sum == (key.length + key.data[0]) * OPERATIONS - OPERATIONS / 2);
    return elapsed;
}

static uint64_t time_capture(PyrKeyView key, int keep_source) {
    PyrStringDict *dict;
    assert(pyr_native_strdict_new(&dict, 1, 0) == 0);
    const unsigned char *source = key.data;
    unsigned char *root = malloc((size_t)key.length);
    assert(root);
    memcpy(root, source, (size_t)key.length);
    key.data = root;
    assert(pyr_native_strdict_set(dict, &key, 1, keep_source, NULL) == 0);
    uint64_t sum = 0;
    uint64_t start = cpu_ns();
    for (unsigned i = 0; i < OPERATIONS; ++i) {
        PyrKeyView result;
        assert(pyr_native_strdict_key(&result, dict, 0) == 0);
        assert((result.owner == NULL) == keep_source);
        sum += result.length + result.data[i % key.length];
        if (result.owner) free(result.owner);
    }
    uint64_t elapsed = cpu_ns() - start;
    assert(sum == (key.length + root[0]) * OPERATIONS);
    assert(pyr_native_strdict_delete(dict, &key) == 0);
    pyr_native_strdict_drop(dict);
    assert(!memcmp(source, root, key.length));
    free(root);
    return elapsed;
}

int main(void) {
    unsigned char body[1920];
    memset(body, 'A', sizeof(body));
    const unsigned lengths[] = {4, sizeof(body)};
    puts("bytes,trial,operations,abi_carrier_ns,abi_parts_ns,ownership_externally_held_ns,ownership_clone_and_drop_ns");
    for (unsigned trial = 0; trial < 7; ++trial) {
        for (unsigned i = 0; i < sizeof(lengths) / sizeof(*lengths); ++i) {
            unsigned length = lengths[i];
            PyrKeyView view = {body, length, 16, length, NULL};
            uint64_t times[4];
            for (unsigned round = 0; round < 4; ++round) {
                unsigned phase = (trial + round) % 4;
                times[phase] = phase < 2 ? time_abi(view, (int)phase)
                    : time_capture(view, phase == 2);
            }
            printf("%u,%u,%u", length, trial, OPERATIONS);
            for (unsigned phase = 0; phase < 4; ++phase) printf(",%" PRIu64, times[phase]);
            putchar('\n');
        }
    }
}
