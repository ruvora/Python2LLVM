#include "ref_list_support.h"
#include "string_owner.h"

#include <stddef.h>
#include <stdlib.h>
#include <string.h>

enum { ASCII = 9, UTF8 = 16, INDEXED = 17 };
static const unsigned char empty[1];
static const PyrKeyView empty_descriptor = {empty, 0, ASCII, 0, NULL};

// A short interior view can pin a much larger shared allocation.
#define DETACH_INTERIOR(root, view) \
    ((root) && (root)->whole.length >= 16384 && (view).length && \
     (view).length <= 1024 && (view).length <= (root)->whole.length / 32)

typedef struct {
    void *root;
    uint32_t start, length;
} RangeSlot;

typedef struct {
    const unsigned char *data;
    void *owner;
    uint64_t shape;
} PackedSlot;

typedef union {
    PyrKeyView wide;
    uintptr_t whole;
    RangeSlot range;
    PackedSlot packed;
} RefSlot;

enum { KIND_BITS = 5, LENGTH_BITS = 29, AUX_BITS = 30 };
#define FIELD_MAX(bits) ((UINT64_C(1) << (bits)) - 1)

_Static_assert(sizeof(RangeSlot) == 16 && _Alignof(RangeSlot) == 8, "range element ABI");
_Static_assert(offsetof(RangeSlot, start) == 8 && offsetof(RangeSlot, length) == 12, "range fields");
_Static_assert(sizeof(PackedSlot) == 24 && _Alignof(PackedSlot) == 8, "packed element ABI");
_Static_assert(offsetof(PackedSlot, shape) == 16, "packed fields");

_Static_assert(sizeof(PyrKeyView) == 40 && _Alignof(PyrKeyView) == 8, "string element ABI");
_Static_assert(sizeof(PyrRefInput) == 56 && offsetof(PyrRefInput, move) == 40, "input ABI");

#ifdef PYR_TRACE_REF_ELEMENTS
extern void pyr_test_ref_copy(size_t bytes);
extern void pyr_test_ref_retain(size_t count);
extern void pyr_test_ref_release(size_t count);
extern void pyr_test_ref_static_borrow(size_t count);
extern void pyr_test_ref_move(size_t count);
extern void pyr_test_ref_pop(size_t count);
#define REF_TRACE(event, count) pyr_test_ref_##event(count)
#else
#define REF_TRACE(event, count) ((void)0)
#endif

void pyr_native_ref_owner_drop(void *owner) {
    PyrSharedString *root = pyr_shared_string_root(owner);
    if (root) {
        REF_TRACE(release, 1);
        if (--root->owners == 0) free(root);
    } else {
        free(owner);
    }
}

static PyrKeyView empty_element(void) {
    return empty_descriptor;
}

static int clone_root(PyrKeyView *out, PyrKeyView view) {
    if (view.kind == INDEXED) {
        pyr_native_string_direct_view(&view, view.data, view.length, view.kind, view.auxiliary);
    }
    const uint64_t limit = PTRDIFF_MAX - offsetof(PyrSharedString, body);
    uint64_t bytes;
    if (view.kind == UTF8 || view.kind == ASCII) {
        bytes = view.auxiliary;
    } else {
        if (view.length > limit / view.kind) return MEMORY_ERROR;
        bytes = view.length * view.kind;
    }
    if (bytes > limit) return MEMORY_ERROR;
    PyrSharedString *root = pyr_shared_string_alloc((size_t)bytes);
    if (!root) return MEMORY_ERROR;
    memcpy(root->body, view.data, (size_t)bytes);
    REF_TRACE(copy, bytes);
    *out = (PyrKeyView){root->body, view.length, view.kind, bytes, pyr_shared_string_token(root)};
    root->whole = *out;
    return 0;
}

static int retain_shared(PyrSharedString *root) {
    if (!root || root->owners == UINT64_MAX) return 0;
    ++root->owners;
    REF_TRACE(retain, 1);
    return 1;
}

static int acquire(PyrKeyView *out, PyrKeyView view, int program_static) {
    if (!view.length) {
        *out = empty_element();
        return 0;
    }
    if (program_static) {
        REF_TRACE(static_borrow, 1);
        view.owner = NULL;
        *out = view;
        return 0;
    }
    if (retain_shared(pyr_shared_string_root(view.owner))) {
        *out = view;
        return 0;
    }
    // A saturated counter is left as-is. An independent allocation can
    // still acquire the value, even when a root cannot grant another reference.
    return clone_root(out, view);
}

#ifdef PYR_REF_ELEMENT_EXPORTS
int pyr_native_ref_acquire(PyrKeyView *out, const PyrKeyView *value, int program_static) {
    return acquire(out, *value, program_static);
}

static int acquire_storage(PyrKeyView *out, PyrKeyView value, int program_static) {
    PyrSharedString *root = pyr_shared_string_root(value.owner);
    // Keep full roots shared, but avoid pinning a large allocation for a tiny view.
    if (DETACH_INTERIOR(root, value)) {
        return clone_root(out, value);
    }
    return acquire(out, value, program_static);
}

int pyr_native_ref_acquire_storage(PyrKeyView *out, const PyrKeyView *value, int program_static) {
    return acquire_storage(out, *value, program_static);
}
#endif

static void **pending_move(const PyrRefInput *input) {
    return input->move && input->view.length && input->view.owner &&
           *input->move == input->view.owner ? input->move : NULL;
}

static size_t stride(uint64_t layout) {
    switch (layout) {
    case PYR_REF_WHOLE: return sizeof(uintptr_t);
    case PYR_REF_RANGE: return sizeof(RangeSlot);
    case PYR_REF_PACKED: return sizeof(PackedSlot);
    case PYR_REF_WIDE: return sizeof(PyrKeyView);
    default: abort();  // Static-only storage is lowered directly by LLVM.
    }
}

static unsigned char *slot_at(const PyrList *list, uint64_t index, size_t bytes) {
    return (unsigned char *)list->data + index * bytes;
}

static void *slot_owner(const void *slot, uint64_t layout) {
    switch (layout) {
    case PYR_REF_WHOLE: {
        uintptr_t handle = *(const uintptr_t *)slot;
        return (handle & 1) ? (void *)handle : NULL;
    }
    case PYR_REF_RANGE: return ((const RangeSlot *)slot)->root;
    case PYR_REF_PACKED: return ((const PackedSlot *)slot)->owner;
    default: return ((const PyrKeyView *)slot)->owner;
    }
}

static PyrKeyView load_slot(const void *slot, uint64_t layout) {
    switch (layout) {
    case PYR_REF_WHOLE: {
        uintptr_t handle = *(const uintptr_t *)slot;
        PyrSharedString *root = pyr_shared_string_root((void *)handle);
        return root ? root->whole : *(const PyrKeyView *)handle;
    }
    case PYR_REF_RANGE: {
        const RangeSlot *range = slot;
        PyrSharedString *root = pyr_shared_string_root(range->root);
        if (!root) return empty_element();
        PyrKeyView result;
        pyr_native_string_range_view(&result, &root->whole, range->start, range->length);
        return result;
    }
    case PYR_REF_PACKED: {
        const PackedSlot *packed = slot;
        uint64_t shape = packed->shape;
        return (PyrKeyView){packed->data, (shape >> KIND_BITS) & FIELD_MAX(LENGTH_BITS),
                            shape & FIELD_MAX(KIND_BITS), shape >> (KIND_BITS + LENGTH_BITS),
                            packed->owner};
    }
    default: return *(const PyrKeyView *)slot;
    }
}

static int encode_slot(RefSlot *slot, PyrKeyView view, uint64_t layout, uint64_t flags) {
    switch (layout) {
    case PYR_REF_WHOLE: {
        if (!view.length) {
            slot->whole = (uintptr_t)&empty_descriptor;
            return 0;
        }
        PyrSharedString *root = pyr_shared_string_root(view.owner);
        if (root && root->whole.data == view.data && root->whole.length == view.length &&
            root->whole.kind == view.kind && root->whole.auxiliary == view.auxiliary) {
            slot->whole = (uintptr_t)view.owner;
            return 0;
        }
        if (!view.owner && (flags & PYR_REF_LITERAL_VIEW)) {
            // Verified whole literal data follows its immutable descriptor.
            slot->whole = (uintptr_t)view.data - sizeof(PyrKeyView);
            return 0;
        }
        return SIZE_ERROR;
    }
    case PYR_REF_RANGE: {
        if (!view.length) {
            slot->range = (RangeSlot){0};
            return 0;
        }
        PyrSharedString *root = pyr_shared_string_root(view.owner);
        uint64_t start;
        if (!root || view.length > UINT32_MAX ||
            !pyr_native_string_range_start(&root->whole, &view, &start) || start > UINT32_MAX)
            return SIZE_ERROR;
        slot->range = (RangeSlot){view.owner, (uint32_t)start, (uint32_t)view.length};
        return 0;
    }
    case PYR_REF_PACKED:
        if (view.kind > FIELD_MAX(KIND_BITS) || view.length > FIELD_MAX(LENGTH_BITS) ||
            view.auxiliary > FIELD_MAX(AUX_BITS)) return SIZE_ERROR;
        slot->packed = (PackedSlot){view.data, view.owner, view.kind | (view.length << KIND_BITS) |
                                    (view.auxiliary << (KIND_BITS + LENGTH_BITS))};
        return 0;
    default:
        slot->wide = view;
        return 0;
    }
}

static int prepare_slot(RefSlot *slot, const PyrRefInput *input, void **move, uint64_t layout) {
    PyrKeyView view = input->view;
    if (!move) {
#ifdef PYR_REF_ELEMENT_EXPORTS
        int status = acquire_storage(&view, view, (input->program_static & PYR_REF_PROGRAM_STATIC) != 0);
#else
        PyrSharedString *root = pyr_shared_string_root(view.owner);
        // Holding a tiny interior view is wasteful when it would pin a large
        // original. Full roots and already independent values stay shared.
        const int detach = DETACH_INTERIOR(root, view);
        int status = detach ? clone_root(&view, view)
            : acquire(&view, view, (input->program_static & PYR_REF_PROGRAM_STATIC) != 0);
#endif
        if (status) return status;
    }
    int status = encode_slot(slot, view, layout, input->program_static);
    if (status && !move) pyr_native_ref_owner_drop(view.owner);
    return status;
}

static void drop_items(PyrList *list, uint64_t layout) {
    const size_t bytes = stride(layout);
    for (uint64_t i = 0; i < list->len; ++i)
        pyr_native_ref_owner_drop(slot_owner(slot_at(list, i, bytes), layout));
}

void pyr_native_ref_list_drop_layout(PyrList *list, uint64_t layout) {
    if (list) drop_items(list, layout);
    pyr_native_list_drop(list);
}

void pyr_native_ref_list_release_layout(PyrList *list, uint64_t layout) {
    if (list && pyr_native_list_last_owner(list)) drop_items(list, layout);
    pyr_native_list_release(list);
}

static void drop_list(PyrList *list, uint64_t layout, uint64_t shared) {
    if (shared) pyr_native_ref_list_release_layout(list, layout);
    else pyr_native_ref_list_drop_layout(list, layout);
}

void pyr_native_ref_list_clear_layout(PyrList *list, uint64_t layout) {
    if (!list) return;
    drop_items(list, layout);
    list->len = 0;
}

int pyr_native_ref_list_init_layout(PyrList *list, const PyrRefInput *inputs, uint64_t count,
                                    uint64_t layout) {
    const size_t bytes = stride(layout);
    // Literal operands remain owned by their producers during preparation.
    for (uint64_t i = 0; i < count; ++i) {
        RefSlot item;
        int status = prepare_slot(&item, &inputs[i], NULL, layout);
        if (status) {
            pyr_native_ref_list_clear_layout(list, layout);
            return status;
        }
        memcpy(slot_at(list, i, bytes), &item, bytes);
        ++list->len;
    }
    return 0;
}

int pyr_native_ref_list_new_layout(PyrList **out, const PyrRefInput *inputs, uint64_t count,
                                   uint64_t shared, uint64_t layout) {
    int status = pyr_native_list_new(out, count, stride(layout), shared);
    if (!status) {
        status = pyr_native_ref_list_init_layout(*out, inputs, count, layout);
        if (status) {
            drop_list(*out, layout, shared);
            *out = NULL;
        }
    }
    return status;
}

static int index_at(const PyrList *list, int64_t index, uint64_t *out) {
    if (index < 0) index += (int64_t)list->len;
    *out = (uint64_t)index;
    return *out < list->len;
}

int pyr_native_ref_list_read_layout(PyrKeyView *out, const PyrList *list, int64_t index,
                                    uint64_t borrow, uint64_t layout) {
    uint64_t at;
    *out = empty_element();
    if (!index_at(list, index, &at)) return INDEX_ERROR;
    PyrKeyView value = load_slot(slot_at(list, at, stride(layout)), layout);
    if (borrow) {
        value.owner = NULL;
        *out = value;
        return 0;
    }
    return acquire(out, value, value.owner == NULL);
}

int pyr_native_ref_list_write_layout(PyrList *list, int64_t index, const PyrRefInput *input,
                                     uint64_t layout) {
    uint64_t at;
    if (!index_at(list, index, &at)) return INDEX_ERROR;
    RefSlot next;
    void **move = pending_move(input);
    int status = prepare_slot(&next, input, move, layout);
    if (status) return status;
    const size_t bytes = stride(layout);
    void *slot = slot_at(list, at, bytes);
    void *previous = slot_owner(slot, layout);
    memcpy(slot, &next, bytes);
    if (move) {
        *move = NULL;
        REF_TRACE(move, 1);
    }
    pyr_native_ref_owner_drop(previous);
    return 0;
}

int pyr_native_ref_list_reserve_compact(PyrList *list, uint64_t bytes) {
    const uint64_t limit = (uint64_t)PTRDIFF_MAX / bytes;
    if (list->len >= limit) return SIZE_ERROR;
    const uint64_t needed = list->len + 1;
    uint64_t capacity = list->cap <= limit / 2 ? list->cap * 2 : limit;
    if (capacity < 4 && limit >= 4) capacity = 4;
    if (capacity < needed) capacity = needed;
    void *data = realloc(list->data, (size_t)(capacity * bytes));
    if (!data) return MEMORY_ERROR;
    list->data = data;
    list->cap = capacity;
    return 0;
}

int pyr_native_ref_list_append_layout(PyrList *list, const PyrRefInput *input, uint64_t layout) {
    const size_t bytes = stride(layout);
    if (list->len >= (uint64_t)PTRDIFF_MAX / bytes) return SIZE_ERROR;
    RefSlot next;
    void **move = pending_move(input);
    int status = prepare_slot(&next, input, move, layout);
    if (status) return status;
    if (list->len == list->cap) {
        status = layout == PYR_REF_WIDE ? pyr_native_list_reserve_one(list, bytes)
                                       : pyr_native_ref_list_reserve_compact(list, bytes);
        if (status) {
            if (!move) pyr_native_ref_owner_drop(slot_owner(&next, layout));
            return status;
        }
    }
    memcpy(slot_at(list, list->len++, bytes), &next, bytes);
    if (move) {
        *move = NULL;
        REF_TRACE(move, 1);
    }
    return 0;
}

int pyr_native_ref_list_pop_layout(PyrKeyView *out, PyrList *list, int64_t index, uint64_t layout) {
    uint64_t at;
    *out = empty_element();
    if (!index_at(list, index, &at)) return INDEX_ERROR;
    const size_t bytes = stride(layout);
    unsigned char *slot = slot_at(list, at, bytes);
    *out = load_slot(slot, layout);
    const uint64_t last = list->len - 1;
    if (at < last) memmove(slot, slot + bytes, (size_t)(last - at) * bytes);
    list->len = last;
    REF_TRACE(pop, 1);
    return 0;
}

static uint64_t boundary(int64_t index, uint64_t len) {
    if (index < 0) index += (int64_t)len;
    if (index < 0) return 0;
    return (uint64_t)index > len ? len : (uint64_t)index;
}

int pyr_native_ref_list_slice_layout(PyrList **out, const PyrList *source, int64_t lower,
                                     int64_t upper, uint64_t step, uint64_t shared, uint64_t layout) {
    *out = NULL;
    if (step != 1) return VALUE_ERROR;
    const uint64_t start = boundary(lower, source->len), stop = boundary(upper, source->len);
    const uint64_t count = stop > start ? stop - start : 0;
    const size_t bytes = stride(layout);
    int status = pyr_native_list_new(out, count, bytes, shared);
    if (status) return status;
    PyrList *list = *out;
    for (uint64_t i = 0; i < count; ++i) {
        const void *slot = slot_at(source, start + i, bytes);
        void *owner = slot_owner(slot, layout);
        if (!owner || retain_shared(pyr_shared_string_root(owner))) {
            memcpy(slot_at(list, i, bytes), slot, bytes);
        } else {
            // For a saturated shared counter or unique owner, copy the
            // current range and encode the new, independent ownership.
            RefSlot next;
            PyrRefInput input = {load_slot(slot, layout), NULL, 0};
            status = prepare_slot(&next, &input, NULL, layout);
            if (status) {
                drop_list(list, layout, shared);
                *out = NULL;
                return status;
            }
            memcpy(slot_at(list, i, bytes), &next, bytes);
        }
        ++list->len;
    }
    return 0;
}

// Wide controls and existing runtime tests retain the original C entry points.
void pyr_native_ref_list_drop(PyrList *list) {
    pyr_native_ref_list_drop_layout(list, PYR_REF_WIDE);
}
void pyr_native_ref_list_release(PyrList *list) {
    pyr_native_ref_list_release_layout(list, PYR_REF_WIDE);
}
int pyr_native_ref_list_new(PyrList **out, const PyrRefInput *inputs, uint64_t count, uint64_t shared) {
    return pyr_native_ref_list_new_layout(out, inputs, count, shared, PYR_REF_WIDE);
}
int pyr_native_ref_list_read(PyrKeyView *out, const PyrList *list, int64_t index, uint64_t borrow) {
    return pyr_native_ref_list_read_layout(out, list, index, borrow, PYR_REF_WIDE);
}
int pyr_native_ref_list_write(PyrList *list, int64_t index, const PyrRefInput *input) {
    return pyr_native_ref_list_write_layout(list, index, input, PYR_REF_WIDE);
}
int pyr_native_ref_list_append(PyrList *list, const PyrRefInput *input) {
    return pyr_native_ref_list_append_layout(list, input, PYR_REF_WIDE);
}
int pyr_native_ref_list_pop(PyrKeyView *out, PyrList *list, int64_t index) {
    return pyr_native_ref_list_pop_layout(out, list, index, PYR_REF_WIDE);
}
int pyr_native_ref_list_slice(PyrList **out, const PyrList *list, int64_t lower, int64_t upper,
                              uint64_t step, uint64_t shared) {
    return pyr_native_ref_list_slice_layout(out, list, lower, upper, step, shared, PYR_REF_WIDE);
}
