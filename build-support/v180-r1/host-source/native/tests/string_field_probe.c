#include "string_owner.h"

#include <assert.h>
#include <inttypes.h>
#include <stdio.h>

int __real_pyr_native_ref_acquire(PyrKeyView *, const PyrKeyView *, int);
int __real_pyr_native_ref_acquire_storage(PyrKeyView *, const PyrKeyView *, int);
int __real_pyr_native_string_concat_shared(PyrKeyView *, const unsigned char *, uint64_t,
    uint64_t, uint64_t, const unsigned char *, uint64_t, uint64_t, uint64_t, unsigned);

static uint64_t concats, preparations, reads, reused_roots, detached_ranges, detached_bytes, largest_root;

int __wrap_pyr_native_string_concat_shared(PyrKeyView *out, const unsigned char *a, uint64_t al,
    uint64_t ak, uint64_t ax, const unsigned char *b, uint64_t bl, uint64_t bk, uint64_t bx, unsigned policy) {
    ++concats;
    return __real_pyr_native_string_concat_shared(out, a, al, ak, ax, b, bl, bk, bx, policy);
}

int __wrap_pyr_native_ref_acquire(PyrKeyView *out, const PyrKeyView *view, int program_static) {
    ++reads;
    return __real_pyr_native_ref_acquire(out, view, program_static);
}

int __wrap_pyr_native_ref_acquire_storage(PyrKeyView *out, const PyrKeyView *view, int program_static) {
    ++preparations;
    PyrSharedString *before = pyr_shared_string_root(view->owner);
    int status = __real_pyr_native_ref_acquire_storage(out, view, program_static);
    if (!status && before && view->length) {
        PyrSharedString *after = pyr_shared_string_root(out->owner);
        assert(after && out->length == view->length);
        if (before == after) {
            ++reused_roots;
        } else if (before->whole.length >= 16384 && view->length <= before->whole.length / 32) {
            assert(after->whole.length == view->length);
            ++detached_ranges;
            detached_bytes += out->auxiliary;
            if (largest_root < before->whole.length) largest_root = before->whole.length;
        }
    }
    return status;
}

__attribute__((destructor))
static void report(void) {
    fprintf(stderr, "string_fields {\"concats\":%" PRIu64 ",\"preparations\":%" PRIu64 ",\"reads\":%" PRIu64
            ",\"reused_roots\":%" PRIu64 ",\"detached_ranges\":%" PRIu64
            ",\"detached_bytes\":%" PRIu64 ",\"largest_root\":%" PRIu64 "}\n",
            concats, preparations, reads, reused_roots, detached_ranges, detached_bytes, largest_root);
}
