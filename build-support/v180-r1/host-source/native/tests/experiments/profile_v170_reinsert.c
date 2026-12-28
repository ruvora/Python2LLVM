/* Phase batches for delete and reinsert with borrowed record values. */
#define _POSIX_C_SOURCE 200809L
#define PYR_STRDICT_RECORD_VALUES
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <time.h>
#include "record_owner.h"
#include "ref_list_support.h"

enum { WIDTH = 2048, ROUNDS = 64, SAMPLES = 9, KEYS = 16 };
enum { KEY_READ, TABLE_DELETE, TABLE_SET, KEY_DROP, TABLE_ITERATE, PHASES };

static uint64_t now(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_THREAD_CPUTIME_ID, &time) == 0);
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

static uint64_t inspect(PyrStringDict *table, const int64_t *values) {
    uint64_t total = 0;
    size_t seen = 0;
    for (int64_t row = pyr_native_strdict_next(table, -1); row >= 0;
         row = pyr_native_strdict_next(table, row)) {
        const void *expected = &values[seen % 2];
        assert(table->entries[row].value == expected);
        total = (total * 31 + *(const int64_t *)expected) % 65521;
        ++seen;
    }
    assert(seen == KEYS);
    return total;
}

#define PHASE(kind, work) do { \
    uint64_t start = now(); \
    for (size_t i = 0; i < WIDTH; ++i) { work; } \
    elapsed[kind] += now() - start; \
} while (0)

int main(void) {
    static const char *names[PHASES] = {
        "key_read", "delete", "reinsert", "key_release", "iterate"
    };
    static const unsigned char alphabet[] = "0123456789ABCDEF";
    unsigned char data[KEYS][4];
    PyrRefInput inputs[KEYS];
    for (size_t key = 0; key < KEYS; ++key) {
        data[key][0] = alphabet[key];
        data[key][1] = data[key][2] = data[key][3] = '0';
        inputs[key] = (PyrRefInput){{data[key], 4, 9, 4, NULL}, NULL, 0};
    }
    PyrList *keys;
    assert(pyr_native_ref_list_new_layout(&keys, inputs, KEYS, 0, PYR_REF_PACKED) == 0);
    int64_t values[] = {13, 19};
    PyrStringDict *tables[WIDTH];
    PyrKeyView copies[WIDTH];
    for (size_t sample = 0; sample < SAMPLES; ++sample) {
        uint64_t elapsed[PHASES] = {0};
        uint64_t checksum = 0;
        for (size_t i = 0; i < WIDTH; ++i) {
            assert(pyr_native_strdict_new(&tables[i], 0, 0) == 0);
            for (size_t key = 0; key < KEYS; ++key) {
                assert(pyr_native_strdict_set(tables[i], &inputs[key].view, &values[0], 0, NULL,
                                              PYR_RECORD_BORROWED, NULL) == 0);
            }
        }
        for (size_t round = 0; round < ROUNDS; ++round) {
            PHASE(KEY_READ, assert(pyr_native_ref_list_read_layout(&copies[i], keys, round % KEYS,
                                                                  0, PYR_REF_PACKED) == 0));
            PHASE(TABLE_DELETE, assert(pyr_native_strdict_delete(tables[i], &copies[i],
                                                                 PYR_RECORD_BORROWED) == 0));
            PHASE(TABLE_SET, assert(pyr_native_strdict_set(tables[i], &copies[i], &values[round % 2],
                                                          0, NULL, PYR_RECORD_BORROWED, NULL) == 0));
            PHASE(KEY_DROP, pyr_native_ref_owner_drop(copies[i].owner));
        }
        PHASE(TABLE_ITERATE, checksum += inspect(tables[i], values));
        for (size_t i = 0; i < WIDTH; ++i) pyr_native_strdict_drop(tables[i], PYR_RECORD_BORROWED);
        for (size_t phase = 0; phase < PHASES; ++phase) {
            printf("%zu %s %" PRIu64 " %" PRIu64 "\n", sample, names[phase], elapsed[phase], checksum);
        }
    }
    pyr_native_ref_list_drop_layout(keys, PYR_REF_PACKED);
}
