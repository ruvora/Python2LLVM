#include "../src/backend/dict_support.h"

#include <assert.h>
#include <limits.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static size_t calls, live, fail_at;

void *__real_malloc(size_t size);
void *__real_calloc(size_t count, size_t size);
void __real_free(void *storage);

void *__wrap_malloc(size_t size) {
    if (++calls == fail_at) return NULL;
    void *p = __real_malloc(size);
    live += p != NULL;
    return p;
}

void *__wrap_calloc(size_t count, size_t size) {
    if (++calls == fail_at) return NULL;
    void *p = __real_calloc(count, size);
    live += p != NULL;
    return p;
}

void __wrap_free(void *p) {
    if (p) {
        assert(live);
        --live;
    }
    __real_free(p);
}

static void same(const PyrDict *d, const PyrDict *original) {
    assert(d->buckets == original->buckets && d->entries == original->entries);
    assert(d->live == original->live && d->len == original->len);
    assert(d->entry_len == original->entry_len && d->entry_cap == original->entry_cap);
    assert(d->bucket_cap == original->bucket_cap && d->bucket_used == original->bucket_used);
}

static void failure_at_each_new_allocation(void) {
    PyrDict *d;
    for (unsigned i = 1; i <= 3; ++i) {
        fail_at = calls + i;
        assert(pyr_native_dict_new(&d, 8, i % 2) == 8 && d == NULL && live == 0);
    }
    fail_at = 0;
    assert(pyr_native_dict_new(&d, UINT64_MAX, 0) == 13 && !d && live == 0);
}

static void transaction_and_order(void) {
    PyrDict *d;
    assert(pyr_native_dict_new(&d, 8, 0) == 0);
    for (int64_t i = 0; i < 8; ++i) pyr_native_dict_fill(d, i, (uint64_t)i + 20);
    const PyrDict before = *d;
    fail_at = calls + 1;
    assert(pyr_native_dict_set(d, 8, 99) == 8 && live == 3);
    same(d, &before);
    fail_at = 0;
    assert(pyr_native_dict_set(d, 8, 99) == 0);
    for (int64_t i = 9; i < 16; ++i) assert(pyr_native_dict_set(d, i, i + 20) == 0);
    for (int64_t i = 0; i < 12; ++i) assert(pyr_native_dict_delete(d, i) == 0);
    for (int64_t i = 0; i < 16; ++i) assert(pyr_native_dict_set(d, i - 16, i) == 0);
    for (int64_t i = -16; i < 0; ++i) assert(pyr_native_dict_delete(d, i) == 0);
    for (int64_t i = 20; i < 24; ++i) assert(pyr_native_dict_set(d, i, i) == 0);
    for (int64_t i = 20; i < 24; ++i) assert(pyr_native_dict_delete(d, i) == 0);
    const PyrDict before_compact = *d;
    const size_t retained = live;
    for (unsigned i = 1; i <= 2; ++i) {
        fail_at = calls + i;
        assert(pyr_native_dict_set(d, 9, 99) == 8 && live == retained);
        same(d, &before_compact);
        int64_t row = -1;
        for (int64_t key = 12; key < 16; ++key) {
            row = pyr_native_dict_next(d, row);
            assert(row >= 0 && d->entries[row].key == key);
            assert(d->entries[row].value == (uint64_t)key + 20);
        }
    }
    fail_at = 0;
    int64_t edges[] = {9, INT64_MIN, INT64_MAX, 0};
    for (unsigned i = 0; i < sizeof(edges) / sizeof(*edges); ++i) {
        assert(pyr_native_dict_set(d, edges[i], i) == 0);
        assert(pyr_native_dict_find(d, edges[i]) >= 0);
    }
    int64_t row = -1;
    for (int64_t key = 12; key < 16; ++key) {
        row = pyr_native_dict_next(d, row);
        assert(d->entries[row].key == key);
    }
    for (unsigned i = 0; i < sizeof(edges) / sizeof(*edges); ++i) {
        row = pyr_native_dict_next(d, row);
        assert(d->entries[row].key == edges[i]);
    }
    assert(pyr_native_dict_next(d, row) == -1);
    pyr_native_dict_drop(d);
    assert(!live);
}

static void bounded_churn_and_rc(void) {
    PyrDict *d;
    assert(pyr_native_dict_new(&d, 0, 1) == 0);
    pyr_native_dict_retain(d);
    pyr_native_dict_release(d);
    for (int64_t i = 0; i < 200000; ++i) {
        assert(pyr_native_dict_set(d, i, i) == 0);
        assert(pyr_native_dict_find(d, i) >= 0);
        assert(pyr_native_dict_delete(d, i) == 0);
        assert(pyr_native_dict_find(d, i) == -1);
        assert(d->entry_cap <= 64 && d->bucket_cap == 8);
    }
    pyr_native_dict_release(d);
    assert(!live);
}

int main(void) {
    failure_at_each_new_allocation();
    transaction_and_order();
    bounded_churn_and_rc();
    printf("transaction, order, allocator failures, and RC passed (%zu alloc attempts)\n", calls);
}
