/* Diagnostic link wrappers. These binaries never enter the release measurement. */
#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdio.h>
#include <time.h>

#ifdef PYR_V170_TRACE_STRING
#define PYR_STRDICT_RECORD_VALUES
#include "strdict_support.h"
#include "ref_list_support.h"
#else
#define PYR_DICT_RECORD_VALUES
#include "dict_support.h"
#endif

typedef enum {
    OUTSIDE, TABLE_NEW, TABLE_SET, TABLE_FIND, TABLE_DELETE, TABLE_DROP,
    KEY_READ, KEY_RELEASE, ERROR_WRAPPER, STAGE_COUNT
} Stage;

typedef struct {
    uint64_t calls, samples, sample_ns, mallocs, callocs, reallocs, bytes, frees, malloc16;
    uint64_t hashes, probe_steps, rehashes, compactions, moved_bytes;
    uint64_t borrows, moves, record_retains, record_releases, unique_frees;
    uint64_t key_copied_bytes, stored_key_copied_bytes, key_retains, key_releases;
} Metrics;

static Metrics metrics[STAGE_COUNT];
static Stage stage;

static uint64_t clock_ns(void) {
    struct timespec value;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &value)) return 0;
    return (uint64_t)value.tv_sec * UINT64_C(1000000000) + (uint64_t)value.tv_nsec;
}

static uint64_t enter(Stage next) {
    stage = next;
    return ++metrics[next].calls % 127 == 1 ? clock_ns() : 0;
}

static void leave(Stage previous, uint64_t started) {
    if (started) {
        Metrics *current = &metrics[stage];
        current->sample_ns += clock_ns() - started;
        ++current->samples;
    }
    stage = previous;
}

#define WRAP(type, fn, category, params, args) \
type __real_##fn params; \
type __wrap_##fn params { \
    Stage previous = stage; \
    uint64_t started = enter(category); \
    type result = __real_##fn args; \
    leave(previous, started); \
    return result; \
}

#define WRAP_VOID(fn, category, params, args) \
void __real_##fn params; \
void __wrap_##fn params { \
    Stage previous = stage; \
    uint64_t started = enter(category); \
    __real_##fn args; \
    leave(previous, started); \
}

WRAP(uint64_t, bench_missing, ERROR_WRAPPER, (uint64_t flags), (flags))

#ifdef PYR_V170_TRACE_STRING
WRAP(int, pyr_native_strrecord_dict_new, TABLE_NEW,
     (PyrStringDict **out, uint64_t capacity, uint64_t shared), (out, capacity, shared))
WRAP(int, pyr_native_strrecord_dict_set, TABLE_SET,
     (PyrStringDict *dict, const PyrKeyView *key, void *value, uint64_t lifetime, void **key_move,
      unsigned mode, void **value_move), (dict, key, value, lifetime, key_move, mode, value_move))
WRAP(int64_t, pyr_native_strrecord_dict_find_parts, TABLE_FIND,
     (const PyrStringDict *dict, const unsigned char *data, uint64_t len, uint64_t kind,
      uint64_t aux), (dict, data, len, kind, aux))
WRAP(int64_t, pyr_native_strrecord_dict_find_static_parts, TABLE_FIND,
     (const PyrStringDict *dict, const unsigned char *data, uint64_t len, uint64_t kind,
      uint64_t aux), (dict, data, len, kind, aux))
WRAP(int, pyr_native_strrecord_dict_delete, TABLE_DELETE,
     (PyrStringDict *dict, const PyrKeyView *key, unsigned mode), (dict, key, mode))
WRAP_VOID(pyr_native_strrecord_dict_drop, TABLE_DROP, (PyrStringDict *dict, unsigned mode), (dict, mode))
WRAP(int, pyr_native_ref_list_read_layout, KEY_READ,
     (PyrKeyView *out, const PyrList *list, int64_t index, uint64_t borrow, uint64_t layout),
     (out, list, index, borrow, layout))
WRAP_VOID(pyr_native_ref_owner_drop, KEY_RELEASE, (void *owner), (owner))
#else
WRAP(int, pyr_native_record_dict_new, TABLE_NEW,
     (PyrDict **out, uint64_t capacity, uint64_t shared), (out, capacity, shared))
WRAP(int, pyr_native_record_dict_set, TABLE_SET,
     (PyrDict *dict, int64_t key, void *value, unsigned mode, void **value_move),
     (dict, key, value, mode, value_move))
WRAP(int64_t, pyr_native_record_dict_find, TABLE_FIND, (const PyrDict *dict, int64_t key), (dict, key))
WRAP(int, pyr_native_record_dict_delete, TABLE_DELETE,
     (PyrDict *dict, int64_t key, unsigned mode), (dict, key, mode))
WRAP_VOID(pyr_native_record_dict_drop, TABLE_DROP, (PyrDict *dict, unsigned mode), (dict, mode))
#endif

void *__real_malloc(size_t bytes);
void *__real_calloc(size_t count, size_t bytes);
void *__real_realloc(void *ptr, size_t bytes);
void __real_free(void *ptr);

void *__wrap_malloc(size_t bytes) {
    ++metrics[stage].mallocs;
    metrics[stage].bytes += bytes;
    metrics[stage].malloc16 += bytes == 16;
    return __real_malloc(bytes);
}

void *__wrap_calloc(size_t count, size_t bytes) {
    ++metrics[stage].callocs;
    metrics[stage].bytes += count * bytes;
    return __real_calloc(count, bytes);
}

void *__wrap_realloc(void *ptr, size_t bytes) {
    ++metrics[stage].reallocs;
    metrics[stage].bytes += bytes;
    return __real_realloc(ptr, bytes);
}

void __wrap_free(void *ptr) {
    metrics[stage].frees += ptr != NULL;
    __real_free(ptr);
}

void pyr_trace_lifetime_hash(void) { ++metrics[stage].hashes; }
void pyr_trace_lifetime_key_copy(uint64_t bytes) { metrics[stage].stored_key_copied_bytes += bytes; }
void pyr_dict_probe_steps(uint64_t count) { metrics[stage].probe_steps += count; }
void pyr_dict_storage_change(int rehashed, int compacted, uint64_t bytes) {
    metrics[stage].rehashes += (unsigned)rehashed;
    metrics[stage].compactions += (unsigned)compacted;
    metrics[stage].moved_bytes += bytes;
}

void pyr_record_dict_event(unsigned event) {
    Metrics *current = &metrics[stage];
    switch (event) {
    case 0: ++current->borrows; break;
    case 1: ++current->moves; break;
    case 2: ++current->record_retains; break;
    case 3: ++current->record_releases; break;
    case 4: ++current->unique_frees; break;
    }
}

void pyr_test_ref_copy(size_t bytes) { metrics[stage].key_copied_bytes += bytes; }
void pyr_test_ref_retain(size_t count) { metrics[stage].key_retains += count; }
void pyr_test_ref_release(size_t count) { metrics[stage].key_releases += count; }
void pyr_test_ref_static_borrow(size_t count) { (void)count; }
void pyr_test_ref_move(size_t count) { (void)count; }
void pyr_test_ref_pop(size_t count) { (void)count; }

__attribute__((destructor)) static void report(void) {
    static const char *names[] = {"outside", "table_new", "table_set", "table_find", "table_delete",
                                  "table_drop", "key_read", "key_release", "error_wrapper"};
    fputs("{", stderr);
    uint64_t overhead = 0;
    for (unsigned i = 0; i < 1024; ++i) {
        uint64_t tick = clock_ns();
        overhead += clock_ns() - tick;
    }
    fprintf(stderr, "\"clock_pair_average_ns\":%" PRIu64 ",\"stages\":{", overhead / 1024);
    for (unsigned i = 0; i < STAGE_COUNT; ++i) {
        if (i) fputc(',', stderr);
        fprintf(stderr, "\"%s\":{", names[i]);
        Metrics *m = &metrics[i];
#define FIELD(key) fprintf(stderr, "\"" #key "\":%" PRIu64, m->key)
#define NEXT(key) do { fputc(',', stderr); FIELD(key); } while (0)
        FIELD(calls); NEXT(samples); NEXT(sample_ns); NEXT(mallocs); NEXT(callocs); NEXT(reallocs);
        NEXT(bytes); NEXT(frees); NEXT(malloc16); NEXT(hashes); NEXT(probe_steps); NEXT(rehashes);
        NEXT(compactions); NEXT(moved_bytes); NEXT(borrows); NEXT(moves); NEXT(record_retains);
        NEXT(record_releases); NEXT(unique_frees); NEXT(key_copied_bytes); NEXT(stored_key_copied_bytes);
        NEXT(key_retains); NEXT(key_releases);
#undef NEXT
#undef FIELD
        fputc('}', stderr);
    }
    fputs("}}\n", stderr);
}
