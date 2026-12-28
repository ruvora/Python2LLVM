/* Test-only translation unit. Use the original string dictionary implementation
   so the probe observes its actual compaction and rehash counters. */
#define PYR_STRDICT_RECORD_VALUES
#define PYR_STRREFDICT_TRACE_CPU
#define PYR_RECORD_DICT_MEASURE
#include "../src/backend/strdict_support.c"
#define MEMORY_ERROR PYR_LIST_MEMORY_ERROR
#include "list_support.h"
#undef MEMORY_ERROR
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>

static uint64_t retains, releases, list_growths, checked_list_slots, checked_table_rows;
static uint64_t table_relocations;
static uint64_t list_slices, sliced_slots, list_finalizations;
static uint64_t dictionary_searches, dictionary_retains;

void pyr_record_dict_event(unsigned event) {
    if (event == PYR_RECORD_EVENT_RETAIN) ++retains;
    if (event == PYR_RECORD_EVENT_RELEASE) ++releases;
}

int __real_pyr_native_list_reserve_one(PyrList *, uint64_t);
int __real_pyr_native_list_slice(PyrList **, const PyrList *, int64_t, int64_t, uint64_t, uint64_t, uint64_t);
void __real_pyr_native_list_release(PyrList *);
int64_t __real_pyr_native_strrecord_dict_find_parts(const PyrStringDict *, const unsigned char *,
    uint64_t, uint64_t, uint64_t);
void __real_pyr_native_strrecord_dict_retain(PyrStringDict *);

int64_t __wrap_pyr_native_strrecord_dict_find_parts(const PyrStringDict *dict, const unsigned char *data,
    uint64_t points, uint64_t kind, uint64_t bytes) {
    ++dictionary_searches;
    return __real_pyr_native_strrecord_dict_find_parts(dict, data, points, kind, bytes);
}

void __wrap_pyr_native_strrecord_dict_retain(PyrStringDict *dict) {
    ++dictionary_retains;
    __real_pyr_native_strrecord_dict_retain(dict);
}

int __wrap_pyr_native_list_slice(PyrList **out, const PyrList *input, int64_t lower, int64_t upper,
    uint64_t stride, uint64_t step, uint64_t shared) {
    int status = __real_pyr_native_list_slice(out, input, lower, upper, stride, step, shared);
    if (!status && getenv("PYR_NESTED_TRACE_GROWTH")) {
        assert(stride == sizeof(void *));
        ++list_slices;
        sliced_slots += (*out)->len;
    }
    return status;
}

void __wrap_pyr_native_list_release(PyrList *list) {
    if (list && getenv("PYR_NESTED_TRACE_GROWTH") && pyr_native_list_last_owner(list)) ++list_finalizations;
    __real_pyr_native_list_release(list);
}

int __wrap_pyr_native_list_reserve_one(PyrList *list, uint64_t stride) {
    if (!getenv("PYR_NESTED_TRACE_GROWTH")) return __real_pyr_native_list_reserve_one(list, stride);
    assert(stride == sizeof(PyrList *) && list->len < 256);
    PyrList *elements[256];
    void *buffers[256];
    uint64_t counts[256];
    uint64_t length = list->len;
    for (uint64_t i = 0; i < length; ++i) {
        elements[i] = ((PyrList **)list->data)[i];
        buffers[i] = elements[i]->data;
        counts[i] = *pyr_record_owners(elements[i]);
    }
    int status = __real_pyr_native_list_reserve_one(list, stride);
    assert(list->len == length);
    if (status == 0) ++list_growths;
    for (uint64_t i = 0; i < length; ++i) {
        PyrList *element = ((PyrList **)list->data)[i];
        assert(element == elements[i] && element->data == buffers[i]);
        assert(*pyr_record_owners(element) == counts[i]);
        ++checked_list_slots;
    }
    return status;
}

int __real_pyr_native_strrecord_dict_set_take(PyrStringDict *, const PyrKeyView *, void *,
                                             uint64_t, void **, void **);
int __wrap_pyr_native_strrecord_dict_set_take(PyrStringDict *dict, const PyrKeyView *key,
    void *value, uint64_t static_key, void **move, void **removed) {
    if (!getenv("PYR_NESTED_TRACE_TABLE"))
        return __real_pyr_native_strrecord_dict_set_take(dict, key, value, static_key, move, removed);
    assert(dict->len < 256);
    void *elements[256], *buffers[256];
    uint64_t counts[256];
    uint64_t size = 0;
    for (uint64_t i = 0; i < dict->entry_len; ++i) {
        if (!live_at(dict, i)) continue;
        elements[size] = dict->entries[i].value;
        buffers[size] = ((PyrList *)elements[size])->data;
        counts[size] = *pyr_record_owners(elements[size]);
        ++size;
    }
    const uint64_t before_retains = retains, before_releases = releases;
    const uint64_t before_compactions = cpu_trace.compactions, before_rows = cpu_trace.moved_rows;
    const uint64_t before_rehash = cpu_trace.rebuild_hashes + cpu_trace.rebuild_cache_hits;
    int status = __real_pyr_native_strrecord_dict_set_take(dict, key, value, static_key, move, removed);
    assert(retains - before_retains <= 1 && releases == before_releases);
    if (cpu_trace.compactions != before_compactions || cpu_trace.moved_rows != before_rows
        || cpu_trace.rebuild_hashes + cpu_trace.rebuild_cache_hits != before_rehash) {
        assert(status == 0 && !*removed && retains == before_retains + 1);
        uint64_t old = 0;
        for (uint64_t row = 0; row < dict->entry_len && old < size; ++row) {
            if (!live_at(dict, row)) continue;
            PyrList *element = dict->entries[row].value;
            assert(element == elements[old] && element->data == buffers[old]);
            assert(*pyr_record_owners(element) == counts[old] + (element == value));
            ++old;
        }
        assert(old == size);
        checked_table_rows += old;
        ++table_relocations;
    }
    return status;
}

__attribute__((destructor))
static void report(void) {
    fprintf(stderr, "relocation {\"list_growths\":%" PRIu64 ",\"checked_list_slots\":%" PRIu64
            ",\"table_relocations\":%" PRIu64 ",\"checked_table_rows\":%" PRIu64
            ",\"compactions\":%" PRIu64 ",\"moved_rows\":%" PRIu64
            ",\"moved_outer_row_bytes\":%" PRIu64 ",\"list_slices\":%" PRIu64
            ",\"sliced_slots\":%" PRIu64 ",\"list_finalizations\":%" PRIu64
            ",\"dictionary_searches\":%" PRIu64 ",\"dictionary_retains\":%" PRIu64 "}\n",
            list_growths, checked_list_slots, table_relocations, checked_table_rows,
            cpu_trace.compactions, cpu_trace.moved_rows, cpu_trace.moved_bytes,
            list_slices, sliced_slots, list_finalizations, dictionary_searches, dictionary_retains);
}
