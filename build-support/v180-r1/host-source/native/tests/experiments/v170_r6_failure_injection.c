/* Link-time fault injection against the frozen r6 contract objects. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#define PYR_STRDICT_RECORD_VALUES
#include "ref_list_support.h"
#include "string_owner.h"

enum { RECORD = 1, MISSING = 2, REINSERT = 3 };
enum { STRING_KEY_ERROR = 14 };

static void *live[128];
static unsigned allocations, record_allocations, record_failure, failed, blocked;
static unsigned delete_calls, insert_calls, pop_calls, diagnostic_calls, owner_releases;
static int fail_insert, block_after_miss;
static PyrKeyView transferred_key;
static void *error_allocation;
static int absent_after_failed_insert;

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void __real_free(void *);

static size_t slot(void *pointer) {
    if (pointer)
        for (size_t i = 0; i < sizeof(live) / sizeof(live[0]); ++i)
            if (live[i] == pointer) return i;
    return sizeof(live) / sizeof(live[0]);
}

static void *remember(void *pointer) {
    if (pointer) {
        for (size_t i = 0; i < sizeof(live) / sizeof(live[0]); ++i) {
            if (!live[i]) {
                live[i] = pointer;
                ++allocations;
                return pointer;
            }
        }
        abort();
    }
    return NULL;
}

static int fail_allocation(void) {
    if (block_after_miss) {
        ++blocked;
        return 1;
    }
    if (fail_insert && !failed) {
        ++failed;
        return 1;
    }
    return 0;
}

void *__wrap_malloc(size_t size) {
    if (PROBE_MODE == RECORD && size == 16 && ++record_allocations == record_failure) {
        ++failed;
        return NULL;
    }
    return fail_allocation() ? NULL : remember(__real_malloc(size));
}

void *__wrap_calloc(size_t count, size_t size) {
    return fail_allocation() ? NULL : remember(__real_calloc(count, size));
}

void *__wrap_realloc(void *pointer, size_t size) {
    if (fail_allocation()) return NULL;
    size_t old = slot(pointer);
    void *replacement = __real_realloc(pointer, size);
    if (old < sizeof(live) / sizeof(live[0]) && (replacement || size == 0)) live[old] = NULL;
    return remember(replacement);
}

void __wrap_free(void *pointer) {
    if (pointer && pointer == error_allocation) {
        assert(diagnostic_calls == 1);
        ++owner_releases;
    }
    size_t old = slot(pointer);
    if (old < sizeof(live) / sizeof(live[0])) live[old] = NULL;
    __real_free(pointer);
}

int __real_pyr_native_strrecord_dict_delete(PyrStringDict *, const PyrKeyView *, unsigned);
int __wrap_pyr_native_strrecord_dict_delete(PyrStringDict *dict, const PyrKeyView *key, unsigned mode) {
    int status = __real_pyr_native_strrecord_dict_delete(dict, key, mode);
    ++delete_calls;
    if (PROBE_MODE == MISSING) {
        assert(status == STRING_KEY_ERROR);
        block_after_miss = 1;
    } else if (PROBE_MODE == REINSERT) {
        assert(status == 0 && pyr_native_strrecord_dict_find(dict, key) == -1);
    }
    return status;
}

int __real_pyr_native_strrecord_dict_set(PyrStringDict *, const PyrKeyView *, void *,
                                        uint64_t, void **, unsigned, void **);
int __wrap_pyr_native_strrecord_dict_set(PyrStringDict *dict, const PyrKeyView *key, void *value,
                                        uint64_t lifetime, void **move, unsigned mode, void **value_move) {
    int inject = PROBE_MODE == REINSERT && delete_calls == 1;
    uint64_t length = dict->len;
    int64_t survivor = inject ? pyr_native_strrecord_dict_next(dict, -1) : -1;
    void *survivor_value = survivor >= 0 ? dict->entries[survivor].value : NULL;
    fail_insert = inject;
    int status = __real_pyr_native_strrecord_dict_set(dict, key, value, lifetime, move, mode, value_move);
    fail_insert = 0;
    if (inject) {
        ++insert_calls;
        assert(status == MEMORY_ERROR && length == 1 && length == dict->len && survivor >= 0);
        int64_t remaining = pyr_native_strrecord_dict_next(dict, -1);
        assert(remaining >= 0 && dict->entries[remaining].value == survivor_value);
        absent_after_failed_insert = pyr_native_strrecord_dict_find(dict, key) == -1;
    }
    return status;
}

int __real_pyr_native_ref_list_pop_layout(PyrKeyView *, PyrList *, int64_t, uint64_t);
int __wrap_pyr_native_ref_list_pop_layout(PyrKeyView *out, PyrList *list, int64_t index, uint64_t layout) {
    int status = __real_pyr_native_ref_list_pop_layout(out, list, index, layout);
    if (PROBE_MODE == MISSING && block_after_miss) {
        assert(status == 0 && out->owner);
        ++pop_calls;
        transferred_key = *out;
        PyrSharedString *root = pyr_shared_string_root(out->owner);
        error_allocation = root ? (void *)root : out->owner;
        assert(slot(error_allocation) < sizeof(live) / sizeof(live[0]));
    }
    return status;
}

void __real_pyr_native_strrecord_dict_key_error(const char *, unsigned, PyrKeyView *);
void __wrap_pyr_native_strrecord_dict_key_error(const char *file, unsigned line, PyrKeyView *view) {
    ++diagnostic_calls;
    if (PROBE_MODE == MISSING) {
        // The generated diagnostic path borrows the view and drops its token after printing.
        assert(!view->owner && owner_releases == 0);
        assert(slot(error_allocation) < sizeof(live) / sizeof(live[0]));
        assert(view->data == transferred_key.data && view->length == transferred_key.length
               && view->kind == transferred_key.kind && view->auxiliary == transferred_key.auxiliary);
    }
    __real_pyr_native_strrecord_dict_key_error(file, line, view);
}

__attribute__((constructor)) static void select_fault(void) {
    if (PROBE_MODE == RECORD) {
        const char *value = getenv("PYR_RECORD_FAIL_AT");
        assert(value);
        record_failure = (unsigned)strtoul(value, NULL, 10);
        assert(record_failure == 1 || record_failure == 2);
    }
}

__attribute__((destructor)) static void verify_cleanup(void) {
    for (size_t i = 0; i < sizeof(live) / sizeof(live[0]); ++i) assert(!live[i]);
    if (PROBE_MODE == RECORD) assert(failed == 1 && record_allocations == record_failure);
    if (PROBE_MODE == MISSING)
        assert(delete_calls == 1 && pop_calls == 1 && diagnostic_calls == 1 && owner_releases == 1 && !blocked);
    if (PROBE_MODE == REINSERT)
        assert(delete_calls == 1 && insert_calls == 1 && failed == 1 && absent_after_failed_insert);
    fprintf(stderr, "probe {\"allocations\":%u,\"failed\":%u,\"blocked\":%u,"
                    "\"delete\":%u,\"pop\":%u,\"error_owner_releases\":%u,\"failed_insert\":%u,\"absent\":%d}\n",
            allocations, failed, blocked, delete_calls, pop_calls, owner_releases, insert_calls, absent_after_failed_insert);
}
