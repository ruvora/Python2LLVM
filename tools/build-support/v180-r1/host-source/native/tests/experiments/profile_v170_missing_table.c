/* Diagnostic phase batches for the approved singleton-table miss. */
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <time.h>
#include "record_owner.h"
#ifdef PYR_V170_TRACE_STRING
#define PYR_STRDICT_RECORD_VALUES
#include "strdict_support.h"
typedef PyrStringDict Table;
typedef PyrKeyView Key;
#define table_new pyr_native_strdict_new
#define table_drop pyr_native_strdict_drop
static const unsigned char present[] = "present";
static const unsigned char absent[] = "absent";
static const unsigned char absent_second[] = "absent-second";
static const Key registered = {present, 7, 9, 7, NULL};
static const Key missing[] = {{absent, 6, 9, 6, NULL}, {absent_second, 13, 9, 13, NULL}};
static int table_set(Table *table, void *record) {
    return pyr_native_strdict_set(table, &registered, record, 1, NULL, PYR_RECORD_BORROWED, NULL);
}
static int64_t find(Table *table, const Key *key) {
    return pyr_native_strdict_find_parts(table, key->data, key->length, key->kind, key->auxiliary);
}
static uint64_t consume(volatile Key *slot) {
    uint64_t length = slot->length;
    assert(slot->kind == 9 && slot->auxiliary == length && !slot->owner);
    return length + slot->data[length - 1];
}
#else
#define PYR_DICT_RECORD_VALUES
#include "dict_support.h"
typedef PyrDict Table;
typedef int64_t Key;
#define table_new pyr_native_dict_new
#define table_drop pyr_native_dict_drop
static const Key missing[] = {-19, -37};
static int table_set(Table *table, void *record) {
    return pyr_native_dict_set(table, 11, record, PYR_RECORD_BORROWED, NULL);
}
static int64_t find(Table *table, const Key *key) {
    return pyr_native_dict_find(table, *key);
}
static uint64_t consume(volatile Key *slot) {
    return (uint64_t)-*slot;
}
#endif

enum { WIDTH = 2048, BATCHES = 64, SAMPLES = 9 };
enum { TABLE_NEW, TABLE_SET, TABLE_MISS, ERROR_SLOT, TABLE_DROP, PHASES };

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
    static const char *names[PHASES] = {"table_new", "table_set", "miss", "payload_copy_consume", "table_drop"};
    uint64_t expected = 0;
    Table *warm;
    assert(table_new(&warm, 0, 0) == 0);
    table_drop(warm, PYR_RECORD_BORROWED);
    for (size_t i = 0; i < 2; ++i) {
        volatile Key error = missing[i];
        expected += consume(&error) * (WIDTH * BATCHES / 2);
    }
    for (size_t sample = 0; sample < SAMPLES; ++sample) {
        uint64_t elapsed[PHASES] = {0}, total = 0;
        for (size_t batch = 0; batch < BATCHES; ++batch) {
            Table *tables[WIDTH];
            int64_t record = 13;
            PHASE(TABLE_NEW, assert(table_new(&tables[i], 1, 0) == 0));
            PHASE(TABLE_SET, assert(table_set(tables[i], &record) == 0));
            PHASE(TABLE_MISS, assert(find(tables[i], &missing[i % 2]) < 0));
            /* Materialize the slot and consume it separately from the probe.
             * Volatile keeps this work in the diagnostic timing region. */
            PHASE(ERROR_SLOT,
                volatile Key error = missing[i % 2];
                total += consume(&error);
            );
            PHASE(TABLE_DROP, table_drop(tables[i], PYR_RECORD_BORROWED));
        }
        assert(total == expected);
        for (size_t phase = 0; phase < PHASES; ++phase) {
            printf("%zu %s %" PRIu64 " %" PRIu64 "\n", sample, names[phase], elapsed[phase], total);
        }
    }
}
