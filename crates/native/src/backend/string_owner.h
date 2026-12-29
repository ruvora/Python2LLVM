#ifndef PYR_NATIVE_STRING_OWNER_H
#define PYR_NATIVE_STRING_OWNER_H

enum { PYR_STRING_INDEXED = 17 };

#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include "strdict_support.h"

typedef struct {
    uint64_t owners;
    PyrKeyView whole;
    unsigned char body[];
} PyrSharedString;

_Static_assert(offsetof(PyrSharedString, body) == 48, "shared string body alignment");

static inline PyrSharedString *pyr_shared_string_alloc(size_t bytes) {
    if (bytes > PTRDIFF_MAX - offsetof(PyrSharedString, body)) return NULL;
    PyrSharedString *root = malloc(offsetof(PyrSharedString, body) + bytes);
    if (root) root->owners = 1;
    return root;
}

static inline void *pyr_shared_string_token(PyrSharedString *root) {
    return (void *)((uintptr_t)root | 1);
}

static inline PyrSharedString *pyr_shared_string_root(void *owner) {
    uintptr_t bits = (uintptr_t)owner;
    return (bits & 1) ? (PyrSharedString *)(bits & ~(uintptr_t)1) : NULL;
}

int pyr_native_string_concat_shared(PyrKeyView *out, const unsigned char *ap, uint64_t al,
                                    uint64_t ak, uint64_t ax, const unsigned char *bp, uint64_t bl,
                                    uint64_t bk, uint64_t bx, unsigned policy);
void pyr_native_string_direct_view(PyrKeyView *out, const unsigned char *data,
                                  uint64_t length, uint64_t kind, uint64_t auxiliary);
int pyr_native_string_range_start(const PyrKeyView *whole, const PyrKeyView *view, uint64_t *start);
void pyr_native_string_range_view(PyrKeyView *out, const PyrKeyView *whole,
                                  uint64_t start, uint64_t length);
int pyr_native_ref_acquire(PyrKeyView *out, const PyrKeyView *value, int program_static);
int pyr_native_ref_acquire_storage(PyrKeyView *out, const PyrKeyView *value, int program_static);
void pyr_native_ref_owner_drop(void *owner);

#endif
