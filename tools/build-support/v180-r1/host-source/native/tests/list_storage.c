/* Controlled, valid realloc outcomes and cleanup checks for the native list object. */
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include "../src/backend/list_support.h"

void *__real_malloc(size_t bytes);
void __real_free(void *pointer);

static unsigned requests;
static unsigned fail_at;
static unsigned live;
static int move_buffer;
static uint64_t old_len;

void *__wrap_malloc(size_t bytes) {
    if (++requests == fail_at) {
        return NULL;
    }
    void *pointer = __real_malloc(bytes + 256);
    assert(pointer);
    ++live;
    return pointer;
}

void __wrap_free(void *pointer) {
    if (pointer) {
        assert(live);
        --live;
    }
    __real_free(pointer);
}

void *__wrap_realloc(void *old, size_t bytes) {
    if (++requests == fail_at) {
        return NULL;
    }
    if (old && !move_buffer) {
        assert(bytes <= 256);
        return old;
    }
    void *pointer = __real_malloc(bytes + 256);
    assert(pointer);
    if (old) {
        memcpy(pointer, old, (size_t)(old_len * sizeof(uint64_t)));
        __real_free(old);
    } else {
        ++live;
    }
    return pointer;
}

int main(void) {
    PyrList *list;
    fail_at = 1;
    assert(pyr_native_list_new(&list, 1, 8, 0) == MEMORY_ERROR && !list && !live);
    fail_at = requests + 2;
    assert(pyr_native_list_new(&list, 1, 8, 0) == MEMORY_ERROR && !list && !live);
    unsigned prior = requests;
    assert(pyr_native_list_new(&list, UINT64_MAX, 8, 0) == SIZE_ERROR && !list && requests == prior);

    fail_at = 0;
    assert(pyr_native_list_new(&list, 1, 8, 0) == 0 && live == 2);
    ((uint64_t *)list->data)[0] = 31;
    list->len = 1;
    assert(pyr_native_list_reserve_one(list, 8) == 0 && list->cap >= 2);
    assert(((uint64_t *)list->data)[0] == 31 && list->len == 1);
    uintptr_t address = (uintptr_t)list->data;
    while (list->len < list->cap) {
        ((uint64_t *)list->data)[list->len++] = 57;
    }
    uint64_t cap = list->cap;
    old_len = list->len;
    move_buffer = 1;
    fail_at = requests + 1;
    assert(pyr_native_list_reserve_one(list, 8) == MEMORY_ERROR);
    assert((uintptr_t)list->data == address && list->cap == cap && list->len == old_len);
    assert(((uint64_t *)list->data)[old_len - 1] == 57);
    fail_at = 0;
    assert(pyr_native_list_reserve_one(list, 8) == 0);
    assert((uintptr_t)list->data != address && list->cap > cap && list->len == old_len);
    assert(((uint64_t *)list->data)[0] == 31);
    assert(((uint64_t *)list->data)[old_len - 1] == 57 && list->len == old_len);
    pyr_native_list_drop(list);
    assert(live == 0);
    assert(pyr_native_list_new(&list, 1, 8, 1) == 0 && live == 2);
    ((uint64_t *)list->data)[0] = 31;
    list->len = old_len = 1;
    pyr_native_list_retain(list);
    assert(pyr_native_list_reserve_one(list, 8) == 0);
    pyr_native_list_release(list);
    assert(live == 2 && ((uint64_t *)list->data)[0] == 31);
    pyr_native_list_release(list);
    assert(live == 0);
    puts("list storage checks passed: partial allocation, size limit, in-place growth, failed growth, moved growth, shared cleanup");
}
