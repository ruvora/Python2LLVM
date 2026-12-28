#include "../src/backend/list_support.h"
#include <assert.h>
#include <stddef.h>
#include <stdlib.h>

int pyr_native_record_list_slice(PyrList **out, const PyrList *source,
                                 int64_t lower, int64_t upper, uint64_t step,
                                 uint64_t shared_list);
int pyr_native_record_list_slice_to(PyrList *out, const PyrList *source,
                                    int64_t lower, int64_t upper);
void pyr_native_record_list_clear(PyrList *list, uint64_t shared_elements);
void pyr_native_record_list_drop(PyrList *list, uint64_t shared_elements, uint64_t shared_list);

void *__real_malloc(size_t size);
void *__real_realloc(void *address, size_t size);
static unsigned allocations_until_failure;
static int fail_growth;

void *__wrap_malloc(size_t size) {
    if (allocations_until_failure && --allocations_until_failure == 0) {
        return NULL;
    }
    return __real_malloc(size);
}

void *__wrap_realloc(void *address, size_t size) {
    return fail_growth ? NULL : __real_realloc(address, size);
}

typedef struct {
    uint64_t owners;
    int64_t value;
} SharedRecord;

static SharedRecord *record(int64_t value) {
    SharedRecord *data = malloc(sizeof(*data));
    assert(data);
    *data = (SharedRecord){1, value};
    return data;
}

int main(void) {
    PyrList *source;
    assert(!pyr_native_list_new(&source, 2, sizeof(void *), 1));
    SharedRecord *first = record(11);
    SharedRecord *second = record(22);
    void **slots = source->data;
    slots[0] = &first->value;
    slots[1] = &second->value;
    source->len = 2;

    for (unsigned stage = 1; stage <= 2; ++stage) {
        PyrList *copy = source;
        allocations_until_failure = stage;
        assert(pyr_native_record_list_slice(&copy, source, 0, 2, 1, 1) == MEMORY_ERROR);
        assert(!copy && source->len == 2 && first->owners == 1 && second->owners == 1);
    }

    // The first prepared obligation must be released if a later retain fails.
    second->owners = UINT64_MAX;
    PyrList *copy = source;
    assert(pyr_native_record_list_slice(&copy, source, 0, 2, 1, 1) == SIZE_ERROR);
    assert(!copy && first->owners == 1 && second->owners == UINT64_MAX);
    void *local_slots[2];
    PyrList local = {local_slots, 0, 2};
    assert(pyr_native_record_list_slice_to(&local, source, 0, 2) == SIZE_ERROR);
    assert(!local.len && first->owners == 1 && second->owners == UINT64_MAX);
    second->owners = 1;
    assert(slots[0] == &first->value && slots[1] == &second->value);
    local.cap = 1;
    assert(pyr_native_record_list_slice_to(&local, source, 0, 2) == SIZE_ERROR);
    assert(!local.len && first->owners == 1 && second->owners == 1);
    local.cap = 2;
    allocations_until_failure = 1;
    assert(!pyr_native_record_list_slice_to(&local, source, -2, 2));
    assert(allocations_until_failure == 1);
    allocations_until_failure = 0;
    assert(local.len == 2 && local_slots[0] == slots[0] && local_slots[1] == slots[1]);
    assert(first->owners == 2 && second->owners == 2);
    pyr_native_record_list_clear(&local, 1);
    assert(!local.len && first->owners == 1 && second->owners == 1);

    fail_growth = 1;
    assert(pyr_native_list_reserve_one(source, sizeof(void *)) == MEMORY_ERROR);
    assert(source->data == slots && source->len == 2 && source->cap == 2);
    fail_growth = 0;
    assert(!pyr_native_list_reserve_one(source, sizeof(void *)));
    assert(((void **)source->data)[0] == &first->value);

    assert(!pyr_native_record_list_slice(&copy, source, -2, 2, 1, 1));
    assert(copy->data != source->data && first->owners == 2 && second->owners == 2);
    pyr_native_list_retain(source);
    pyr_native_record_list_drop(source, 1, 1);
    assert(first->owners == 2 && second->owners == 2);
    pyr_native_record_list_drop(source, 1, 1);
    assert(first->owners == 1 && second->owners == 1);
    assert(*(int64_t *)((void **)copy->data)[0] == 11);
    pyr_native_record_list_drop(copy, 1, 1);
    return 0;
}
