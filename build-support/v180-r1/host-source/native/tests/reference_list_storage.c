// Test the V167 ownership contract with deterministic allocator failures.
#include "../src/backend/ref_list_support.h"
#include "../src/backend/string_owner.h"

#include <assert.h>
#include <stdlib.h>
#include <string.h>

static long remaining = -1;
static size_t allocations, releases;

void *__real_malloc(size_t bytes);
void *__real_realloc(void *pointer, size_t bytes);
void __real_free(void *pointer);

static int failing(void) {
    return remaining >= 0 && remaining-- == 0;
}

void *__wrap_malloc(size_t bytes) {
    if (failing()) return NULL;
    void *pointer = __real_malloc(bytes);
    allocations += pointer != NULL;
    return pointer;
}

void *__wrap_realloc(void *pointer, size_t bytes) {
    if (failing()) return NULL;
    int new_buffer = pointer == NULL;
    void *out = __real_realloc(pointer, bytes);
    allocations += new_buffer && out != NULL;
    return out;
}

void __wrap_free(void *pointer) {
    releases += pointer != NULL;
    __real_free(pointer);
}

static uint64_t *owners(PyrKeyView view) {
    uintptr_t token = (uintptr_t)view.owner;
    assert(token & 1);
    return (uint64_t *)(token & ~(uintptr_t)1);
}

int main(void) {
    const unsigned char first[] = "first";
    const unsigned char second[] = "second";
    const PyrRefInput a = {{first, 5, 9, 5, NULL}, NULL, 0};
    const PyrRefInput b = {{second, 6, 9, 6, NULL}, NULL, 0};
    const PyrRefInput inputs[] = {a, b};
    PyrList *list = NULL, *copy = NULL;
    PyrKeyView old, value;

    uint64_t slots[6];
    PyrList stack = {slots, 0, 2};
    remaining = 1;
    assert(pyr_native_ref_list_init_layout(&stack, inputs, 2, PYR_REF_PACKED) == MEMORY_ERROR);
    assert(stack.data == slots && stack.len == 0 && stack.cap == 2 && allocations == releases);
    assert(!pyr_native_ref_list_init_layout(&stack, inputs, 2, PYR_REF_PACKED));
    assert(!pyr_native_ref_list_pop_layout(&value, &stack, 0, PYR_REF_PACKED));
    pyr_native_ref_list_clear_layout(&stack, PYR_REF_PACKED);
    assert(stack.data == slots && stack.len == 0 && !memcmp(value.data, first, 5));
    pyr_native_ref_owner_drop(value.owner);
    assert(allocations == releases);

    // The last item fails after the first item and both buffers succeed.
    remaining = 3;
    assert(pyr_native_ref_list_new(&list, inputs, 2, 0) == MEMORY_ERROR);
    assert(!list && allocations == releases);
    assert(!pyr_native_ref_list_new(&list, inputs, 2, 0));
    assert(!pyr_native_ref_list_read(&old, list, 0, 0));
    assert(*owners(old) == 2);

    const size_t before_borrow = allocations;
    assert(!pyr_native_ref_list_read(&value, list, 0, 1));
    assert(!value.owner && value.data == old.data && *owners(old) == 2);
    assert(allocations == before_borrow);

    // A saturated shared token can fail to obtain an independent copy.
    PyrKeyView other = ((PyrKeyView *)list->data)[1];
    *owners(other) = UINT64_MAX;
    remaining = 2;
    assert(pyr_native_ref_list_slice(&copy, list, 0, 2, 1, 0) == MEMORY_ERROR);
    assert(!copy && *owners(old) == 2 && *owners(other) == UINT64_MAX);
    *owners(other) = 1;

    assert(!pyr_native_ref_list_slice(&copy, list, 0, 2, 1, 0));
    assert(*owners(old) == 3 && *owners(other) == 2);
    assert(!pyr_native_ref_list_write(copy, 0, &b));
    assert(*owners(old) == 2 && ((PyrKeyView *)list->data)[0].data == old.data);
    pyr_native_ref_list_drop(copy);

    // The prepared value and its source retain their ownership when growth fails.
    PyrRefInput moved = {old, &old.owner, 0};
    void *buffer = list->data;
    remaining = 0;
    assert(pyr_native_ref_list_append(list, &moved) == MEMORY_ERROR);
    assert(list->data == buffer && list->len == 2 && old.owner && *owners(old) == 2);
    assert(!pyr_native_ref_list_append(list, &moved));
    assert(!old.owner && list->len == 3);

    // Pop uses the existing token and succeeds while the allocator is failing.
    size_t allocs = allocations, drops = releases;
    remaining = 0;
    assert(!pyr_native_ref_list_pop(&value, list, 0));
    assert(value.data == old.data && *owners(value) == 2);
    assert(list->len == 2 && allocations == allocs && releases == drops);
    assert(!memcmp(((PyrKeyView *)list->data)[0].data, second, 6));
    pyr_native_ref_list_drop(list);
    assert(*owners(value) == 1 && !memcmp(value.data, first, 5));
    pyr_native_ref_owner_drop(value.owner);

    // Two views of one indexed root keep their own bounds and ownership tickets.
    unsigned char mixed[256];
    for (size_t i = 0; i < sizeof(mixed); i += 2) {
        mixed[i] = 0xc3;
        mixed[i + 1] = 0xa9;
    }
    remaining = -1;
    assert(!pyr_native_string_concat_shared(&old, mixed, 128, 16, sizeof(mixed),
                                            first, 5, 9, 5, 2));
    assert(old.kind == 17 && old.length == 133);
    PyrRefInput windows[] = {{old, NULL, 0}, {old, NULL, 0}};
    windows[0].view.length = windows[1].view.length = 2;
    windows[0].view.auxiliary = 127;
    windows[1].view.auxiliary = 128;
    assert(!pyr_native_ref_list_new(&list, windows, 2, 0));
    assert(*owners(old) == 3);
    pyr_native_ref_owner_drop(old.owner);
    assert(!pyr_native_ref_list_pop(&value, list, 0));
    pyr_native_ref_list_drop(list);
    assert(*owners(value) == 1);
    PyrKeyView direct;
    pyr_native_string_direct_view(&direct, value.data, value.length, value.kind, value.auxiliary);
    assert(direct.length == 2 && direct.auxiliary == 3 && !memcmp(direct.data, "\xc3\xa9" "f", 3));
    pyr_native_ref_owner_drop(value.owner);
    assert(allocations == releases);

    // Range16 preserves both indexed slices while their common root moves
    // through a list slice, a middle pop and a final owner transfer.
    assert(!pyr_native_string_concat_shared(&old, mixed, 128, 16, sizeof(mixed),
                                            first, 5, 9, 5, 2));
    windows[0] = windows[1] = (PyrRefInput){old, NULL, 0};
    windows[0].view.length = windows[1].view.length = 2;
    windows[0].view.auxiliary = 127;
    windows[1].view.auxiliary = 128;
    assert(!pyr_native_ref_list_new_layout(&list, windows, 2, 0, PYR_REF_RANGE));
    assert(!pyr_native_ref_list_slice_layout(&copy, list, 0, 2, 1, 0, PYR_REF_RANGE));
    assert(*owners(old) == 5);
    remaining = 0;
    assert(!pyr_native_ref_list_pop_layout(&value, list, 0, PYR_REF_RANGE));
    assert(*owners(old) == 5);
    pyr_native_ref_list_drop_layout(list, PYR_REF_RANGE);
    pyr_native_ref_list_drop_layout(copy, PYR_REF_RANGE);
    pyr_native_ref_owner_drop(old.owner);
    assert(*owners(value) == 1);
    pyr_native_string_direct_view(&direct, value.data, value.length, value.kind, value.auxiliary);
    assert(direct.length == 2 && direct.auxiliary == 3 && !memcmp(direct.data, "\xc3\xa9" "f", 3));
    pyr_native_ref_owner_drop(value.owner);
    assert(allocations == releases);

    // Wide information that does not fit Packed24 must fail before publication.
    remaining = -1;
    assert(!pyr_native_ref_list_new_layout(&list, NULL, 0, 0, PYR_REF_PACKED));
    PyrRefInput out_of_range = a;
    out_of_range.program_static = PYR_REF_PROGRAM_STATIC;
    out_of_range.view.length = UINT64_C(1) << 29;
    assert(pyr_native_ref_list_append_layout(list, &out_of_range, PYR_REF_PACKED) == SIZE_ERROR);
    assert(!list->data && !list->len && !list->cap);
    out_of_range.view = a.view;
    out_of_range.view.auxiliary = UINT64_C(1) << 30;
    assert(pyr_native_ref_list_append_layout(list, &out_of_range, PYR_REF_PACKED) == SIZE_ERROR);
    assert(!list->data && !list->len && !list->cap);
    out_of_range.view = a.view;
    out_of_range.view.kind = UINT64_C(1) << 5;
    assert(pyr_native_ref_list_append_layout(list, &out_of_range, PYR_REF_PACKED) == SIZE_ERROR);
    assert(!list->data && !list->len && !list->cap);
    // Metadata-only probe. Neither read nor destruction reads the declared body.
    out_of_range.view = (PyrKeyView){first, (UINT64_C(1) << 29) - 1, 16, (UINT64_C(1) << 30) - 1, NULL};
    assert(!pyr_native_ref_list_append_layout(list, &out_of_range, PYR_REF_PACKED));
    assert(!pyr_native_ref_list_read_layout(&value, list, 0, 1, PYR_REF_PACKED));
    assert(value.length == out_of_range.view.length && value.auxiliary == out_of_range.view.auxiliary);
    pyr_native_ref_list_drop_layout(list, PYR_REF_PACKED);
    assert(allocations == releases);

    // One small view must release the large original before the list dies.
    unsigned char large[16384];
    memset(large, 'a', sizeof(large));
    assert(!pyr_native_string_concat_shared(&old, large, sizeof(large), 9, sizeof(large),
                                            large, sizeof(large), 9, sizeof(large), 0));
    const PyrRefInput sparse = {{old.data + 1, 3, 9, 3, old.owner}, NULL, 0};
    assert(!pyr_native_ref_list_new_layout(&list, &sparse, 1, 0, PYR_REF_WIDE));
    assert(*owners(old) == 1);
    drops = releases;
    pyr_native_ref_owner_drop(old.owner);
    assert(releases == drops + 1);
    assert(!pyr_native_ref_list_read_layout(&value, list, 0, 1, PYR_REF_WIDE));
    assert(value.length == 3 && !memcmp(value.data, "aaa", 3));
    pyr_native_ref_list_drop_layout(list, PYR_REF_WIDE);
    assert(allocations == releases);

    // Whole8 can hold a static descriptor and a dynamic token in one array.
    struct { PyrKeyView descriptor; unsigned char bytes[4]; } literal = {
        {NULL, 4, 9, 4, NULL}, "text",
    };
    literal.descriptor.data = literal.bytes;
    assert(!pyr_native_string_concat_shared(&old, first, 5, 9, 5, second, 6, 9, 6, 0));
    PyrRefInput mixed_slots[] = {
        {literal.descriptor, NULL, PYR_REF_PROGRAM_STATIC | PYR_REF_LITERAL_VIEW},
        {old, NULL, 0},
    };
    assert(!pyr_native_ref_list_new_layout(&list, mixed_slots, 2, 0, PYR_REF_WHOLE));
    remaining = 0;
    assert(!pyr_native_ref_list_pop_layout(&value, list, 0, PYR_REF_WHOLE));
    assert(value.data == literal.bytes && !value.owner);
    assert(!pyr_native_ref_list_pop_layout(&value, list, 0, PYR_REF_WHOLE));
    assert(value.owner == old.owner && *owners(old) == 2);
    pyr_native_ref_list_drop_layout(list, PYR_REF_WHOLE);
    pyr_native_ref_owner_drop(value.owner);
    pyr_native_ref_owner_drop(old.owner);
    assert(allocations == releases);
    return 0;
}
