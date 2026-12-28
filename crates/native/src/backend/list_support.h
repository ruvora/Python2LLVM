#ifndef PYR_NATIVE_LIST_SUPPORT_H
#define PYR_NATIVE_LIST_SUPPORT_H

#include <stdint.h>

typedef struct {
    void *data;
    uint64_t len;
    uint64_t cap;
} PyrList;

enum { INDEX_ERROR = 5, MEMORY_ERROR = 8, VALUE_ERROR = 10, SIZE_ERROR = 11 };

static inline uint64_t pyr_native_list_boundary(int64_t index, uint64_t len) {
    int64_t normalized = index < 0 ? index + (int64_t)len : index;
    if (normalized < 0) {
        return 0;
    }
    return (uint64_t)normalized > len ? len : (uint64_t)normalized;
}

int pyr_native_list_new(PyrList **out, uint64_t count, uint64_t stride, uint64_t shared);
int pyr_native_list_init(PyrList *list, uint64_t count, uint64_t stride);
void pyr_native_list_drop_buffer(PyrList *list);
void pyr_native_list_drop(PyrList *list);
void pyr_native_list_retain(PyrList *list);
int pyr_native_list_last_owner(const PyrList *list);
void pyr_native_list_release(PyrList *list);
int pyr_native_list_reserve_one(PyrList *list, uint64_t stride);
int pyr_native_list_slice(PyrList **out, const PyrList *list, int64_t lower, int64_t upper,
                          uint64_t stride, uint64_t step, uint64_t shared);

#endif
