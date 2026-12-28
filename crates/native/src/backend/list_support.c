#include "list_support.h"
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

_Static_assert(sizeof(PyrList) == 24 && _Alignof(PyrList) == 8, "unexpected list ABI");
_Static_assert(offsetof(PyrList, len) == 8 && offsetof(PyrList, cap) == 16, "unexpected list fields");

typedef struct {
    uint64_t owners;
    PyrList list;
} PyrSharedList;

_Static_assert(sizeof(PyrSharedList) == 32, "unexpected shared list ABI");

int pyr_native_list_new(PyrList **out, uint64_t count, uint64_t stride, uint64_t shared) {
    *out = NULL;
    if (count > (uint64_t)PTRDIFF_MAX / stride) {
        return SIZE_ERROR;
    }
    void *owner = malloc(shared ? sizeof(PyrSharedList) : sizeof(PyrList));
    if (!owner) {
        return MEMORY_ERROR;
    }
    PyrList *list = owner;
    if (shared) {
        PyrSharedList *allocation = owner;
        allocation->owners = 1;
        list = &allocation->list;
    }
    int status = pyr_native_list_init(list, count, stride);
    if (status) {
        free(owner);
        return status;
    }
    *out = list;
    return 0;
}

int pyr_native_list_init(PyrList *list, uint64_t count, uint64_t stride) {
    if (count > (uint64_t)PTRDIFF_MAX / stride) {
        return SIZE_ERROR;
    }
    void *data = count ? malloc((size_t)(count * stride)) : NULL;
    if (count && !data) {
        return MEMORY_ERROR;
    }
    *list = (PyrList){ .data = data, .len = 0, .cap = count };
    return 0;
}

/* A request frame borrows scalar bytes. Publish a shared Native list only
 * after its data and header are initialized. */
int pyr_native_service_list_copy(PyrList **out, const void *data, uint64_t count, uint64_t stride) {
    int status = pyr_native_list_new(out, count, stride, 1);
    if (status) {
        return status;
    }
    if (count) {
        memcpy((*out)->data, data, (size_t)(count * stride));
    }
    (*out)->len = count;
    return 0;
}

void pyr_native_list_drop_buffer(PyrList *list) {
    if (list) {
        free(list->data);
    }
}

static PyrSharedList *shared_header(PyrList *list) {
    return (PyrSharedList *)((unsigned char *)list - offsetof(PyrSharedList, list));
}

int pyr_native_list_last_owner(const PyrList *list) {
    const unsigned char *header = (const unsigned char *)list - offsetof(PyrSharedList, list);
    return ((const PyrSharedList *)header)->owners == 1;
}

void pyr_native_list_retain(PyrList *list) {
    if (list) {
        ++shared_header(list)->owners;
    }
}

void pyr_native_list_release(PyrList *list) {
    if (list) {
        PyrSharedList *allocation = shared_header(list);
        if (--allocation->owners == 0) {
            free(list->data);
            free(allocation);
        }
    }
}

void pyr_native_list_drop(PyrList *list) {
    if (list) {
        free(list->data);
        free(list);
    }
}

int pyr_native_list_reserve_one(PyrList *list, uint64_t stride) {
    uint64_t limit = (uint64_t)PTRDIFF_MAX / stride;
    if (list->len >= limit) {
        return SIZE_ERROR;
    }
    uint64_t needed = list->len + 1;
#ifdef PYR_LIST_COMPARE_DOUBLE_GROWTH
    uint64_t extra = list->cap;
#else
    uint64_t extra = list->cap / 2;
#endif
    uint64_t grown = extra <= limit - list->cap ? list->cap + extra : limit;
    if (grown < 4 && limit >= 4) {
        grown = 4;
    }
    uint64_t capacity = grown < needed ? needed : grown;
    void *data = realloc(list->data, (size_t)(capacity * stride));
    if (!data) {
        return MEMORY_ERROR;
    }
    list->data = data;
    list->cap = capacity;
    return 0;
}

int pyr_native_list_slice(PyrList **out, const PyrList *list, int64_t lower, int64_t upper,
                          uint64_t stride, uint64_t step, uint64_t shared) {
    *out = NULL;
    if (step == 0) {
        return VALUE_ERROR;
    }
    uint64_t start = pyr_native_list_boundary(lower, list->len);
    uint64_t stop = pyr_native_list_boundary(upper, list->len);
    uint64_t count = stop > start ? stop - start : 0;
    int status = pyr_native_list_new(out, count, stride, shared);
    if (status) {
        return status;
    }
    if (count) {
        const unsigned char *data = list->data;
        memcpy((*out)->data, data + start * stride, (size_t)(count * stride));
    }
    (*out)->len = count;
    return 0;
}
