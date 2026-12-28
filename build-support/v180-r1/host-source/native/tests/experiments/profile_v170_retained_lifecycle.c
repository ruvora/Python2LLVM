/*
 * Separate the retained-return lifecycle phases using the frozen product C
 * table object. Batching changes locality, so these times are diagnostic.
 */
#define _POSIX_C_SOURCE 200809L
#define PYR_STRDICT_RECORD_VALUES
#include "strdict_support.h"
#include "record_owner.h"
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <time.h>

enum { WIDTH = 2048, BATCHES = 64, SAMPLES = 9 };
enum {
    RECORD_NEW, TABLE_NEW, TABLE_SET, TABLE_LOOKUP, READ_OWNERSHIP,
    TABLE_DELETE, TABLE_DROP, TRANSFER_CLEANUP, RETURNED_DROP, PHASES
};

typedef struct {
    uint64_t owners;
    int64_t value;
} Storage;

static uint64_t now(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_THREAD_CPUTIME_ID, &time) == 0);
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

#define PHASE(kind, work) do { \
    uint64_t started = now(); \
    for (size_t i = 0; i < WIDTH; ++i) { work; } \
    elapsed[kind] += now() - started; \
} while (0)

int main(void) {
    static const char *names[PHASES] = {
        "record_new", "table_new", "table_set", "table_lookup", "read_ownership",
        "table_delete", "table_drop", "transfer_cleanup", "drop_returned"
    };
    static const unsigned char bytes[] = "present";
    const PyrKeyView key = {bytes, 7, 9, 7, NULL};
    PyrStringDict *warm;
    assert(pyr_native_strdict_new(&warm, 0, 0) == 0);
    pyr_native_strdict_drop(warm, PYR_RECORD_SHARED);
    int64_t expected = 0;
    for (uint64_t i = 0; i < WIDTH * BATCHES; ++i) expected += (int64_t)(i % 31);
    for (size_t sample = 0; sample < SAMPLES; ++sample) {
        uint64_t elapsed[PHASES] = {0};
        int64_t total = 0;
        for (size_t batch = 0; batch < BATCHES; ++batch) {
            PyrStringDict *tables[WIDTH];
            Storage *records[WIDTH];
            void *owned[WIDTH];
            PHASE(RECORD_NEW,
                records[i] = malloc(sizeof(*records[i]));
                assert(records[i]);
                records[i]->owners = 1;
                records[i]->value = (int64_t)((batch * WIDTH + i) % 31);
            );
            PHASE(TABLE_NEW,
                assert(pyr_native_strdict_new(&tables[i], 1, 0) == 0);
            );
            PHASE(TABLE_SET,
                assert(pyr_native_strdict_set(tables[i], &key, &records[i]->value,
                                              1, NULL, PYR_RECORD_SHARED, NULL) == 0);
            );
            PHASE(TABLE_LOOKUP,
                int64_t row = pyr_native_strdict_find_parts(tables[i], key.data, key.length, key.kind, key.auxiliary);
                assert(row == 0);
                owned[i] = tables[i]->entries[row].value;
            );
            PHASE(READ_OWNERSHIP,
                assert(pyr_record_try_retain(owned[i]));
                assert(pyr_record_try_retain(owned[i]));
            );
            PHASE(TABLE_DELETE,
                assert(pyr_native_strdict_delete(tables[i], &key, PYR_RECORD_SHARED) == 0);
            );
            PHASE(TABLE_DROP,
                pyr_native_strdict_drop(tables[i], PYR_RECORD_SHARED);
            );
            PHASE(TRANSFER_CLEANUP,
                pyr_record_release(&records[i]->value);
                pyr_record_release(owned[i]);
            );
            PHASE(RETURNED_DROP,
                total += *(int64_t *)owned[i];
                pyr_record_release(owned[i]);
            );
        }
        assert(total == expected);
        for (size_t phase = 0; phase < PHASES; ++phase) {
            printf("%zu %s %" PRIu64 " %" PRId64 "\n", sample, names[phase], elapsed[phase], total);
        }
    }
}
