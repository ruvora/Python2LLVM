#include "list_support.h"
#include "record_owner.h"
#include <stdlib.h>

_Static_assert(sizeof(void *) == 8, "record list requires 8-byte reference slots");

static uint64_t *owners(void *record) {
    return (uint64_t *)((unsigned char *)record - sizeof(uint64_t));
}

static void release_record(void *record) {
    uint64_t *count = owners(record);
    pyr_record_dict_event(PYR_RECORD_EVENT_RELEASE);
    if (--*count == 0) {
        free(count);
    }
}

void pyr_native_record_list_clear(PyrList *list, uint64_t shared_elements) {
    if (!list) {
        return;
    }
    void **items = list->data;
    uint64_t count = list->len;
    list->len = 0;
    for (uint64_t index = 0; index < count; ++index) {
        if (shared_elements) {
            release_record(items[index]);
        } else {
            free(items[index]);
        }
    }
}

void pyr_native_record_list_drop(PyrList *list, uint64_t shared_elements, uint64_t shared_list) {
    if (!list) {
        return;
    }
    if (!shared_list || pyr_native_list_last_owner(list)) {
        pyr_native_record_list_clear(list, shared_elements);
    }
    if (shared_list) {
        pyr_native_list_release(list);
    } else {
        pyr_native_list_drop(list);
    }
}

int pyr_native_record_list_slice(PyrList **out, const PyrList *source,
                                 int64_t lower, int64_t upper, uint64_t step,
                                 uint64_t shared_list) {
    PyrList *prepared;
    *out = NULL;
    int status = pyr_native_list_slice(&prepared, source, lower, upper, sizeof(void *), step, shared_list);
    if (status) {
        return status;
    }
    uint64_t count = prepared->len;
    void **items = prepared->data;
    // Copied pointers acquire independent obligations one by one.
    prepared->len = 0;
    for (; prepared->len < count; ++prepared->len) {
        uint64_t *references = owners(items[prepared->len]);
        if (*references == UINT64_MAX) {
            pyr_native_record_list_drop(prepared, 1, shared_list);
            return SIZE_ERROR;
        }
        ++*references;
        pyr_record_dict_event(PYR_RECORD_EVENT_RETAIN);
    }
    *out = prepared;
    return 0;
}

int pyr_native_compound_list_slice(PyrList **out, const PyrList *source,
                                   int64_t lower, int64_t upper, uint64_t step,
                                   uint64_t shared, PyrList *preallocated) {
    PyrList *result = preallocated;
    *out = NULL;
    uint64_t count;
    if (result) {
        uint64_t first = pyr_native_list_boundary(lower, source->len);
        uint64_t end = pyr_native_list_boundary(upper, source->len);
        count = end > first ? end - first : 0;
        if (count > result->cap) return SIZE_ERROR;
        void **items = result->data;
        void *const *original = source->data;
        for (uint64_t i = 0; i < count; ++i) items[i] = original[first + i];
    } else {
        int status = pyr_native_list_slice(&result, source, lower, upper, sizeof(void *), step, shared);
        if (status) return status;
        count = result->len;
    }
    void **items = result->data;
    result->len = 0;
    for (uint64_t i = 0; i < count; ++i) {
        if (!pyr_record_slot_prepare(items[i], PYR_RECORD_SHARED, NULL)) {
            // Each copied pointer still has an owner in source. Undo only
            // the increments already performed, without invoking a destructor.
            while (i) {
                --*pyr_record_owners(items[--i]);
                pyr_record_dict_event(PYR_RECORD_EVENT_RELEASE);
            }
            if (!preallocated) {
                if (shared) pyr_native_list_release(result);
                else pyr_native_list_drop(result);
            }
            return SIZE_ERROR;
        }
    }
    result->len = count;
    *out = result;
    return 0;
}

int pyr_native_record_list_slice_to(PyrList *out, const PyrList *source,
                                    int64_t lower, int64_t upper) {
    uint64_t start = pyr_native_list_boundary(lower, source->len);
    uint64_t stop = pyr_native_list_boundary(upper, source->len);
    uint64_t count = stop > start ? stop - start : 0;
    out->len = 0;
    if (count > out->cap) {
        return SIZE_ERROR;
    }
    void **items = out->data;
    void *const *original = source->data;
    for (uint64_t index = 0; index < count; ++index) {
        void *item = original[start + index];
        uint64_t *references = owners(item);
        if (*references == UINT64_MAX) {
            out->len = index;
            pyr_native_record_list_clear(out, 1);
            return SIZE_ERROR;
        }
        ++*references;
        pyr_record_dict_event(PYR_RECORD_EVENT_RETAIN);
        items[index] = item;
    }
    out->len = count;
    return 0;
}
