// Build with PYR_STRDICT_REFERENCE_VALUES and wrap malloc, calloc, and free.
#include "../src/backend/string_owner.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static size_t calls, live, fail_at, also_fail_at;
void *__real_malloc(size_t bytes);
void *__real_calloc(size_t count, size_t bytes);
void __real_free(void *pointer);

void *__wrap_malloc(size_t bytes) {
    if (++calls == fail_at || calls == also_fail_at) return NULL;
    void *ptr = __real_malloc(bytes);
    live += ptr != NULL;
    return ptr;
}

void *__wrap_calloc(size_t count, size_t bytes) {
    if (++calls == fail_at || calls == also_fail_at) return NULL;
    void *ptr = __real_calloc(count, bytes);
    live += ptr != NULL;
    return ptr;
}

void __wrap_free(void *ptr) {
    if (ptr) {
        assert(live);
        --live;
    }
    __real_free(ptr);
}

static PyrKeyView ascii(const char *text) {
    size_t length = strlen(text);
    return (PyrKeyView){(const unsigned char *)text, length, 9, length, NULL};
}

static void same_dict(const PyrStringDict *dict, const PyrStringDict *before) {
    assert(dict->entries == before->entries && dict->live == before->live);
    assert(dict->buckets == before->buckets && dict->bucket_used == before->bucket_used);
    assert(dict->len == before->len && dict->entry_len == before->entry_len);
    assert(dict->entry_cap == before->entry_cap && dict->bucket_cap == before->bucket_cap);
}

static void compaction_failure(void) {
    PyrStringDict *dict;
    assert(!pyr_native_strdict_new(&dict, 0, 0));
    const PyrKeyView value = ascii("original");
    for (unsigned i = 0; i < 48; ++i) {
        char bytes[8];
        snprintf(bytes, sizeof(bytes), "%u", i);
        PyrKeyView key = ascii(bytes);
        assert(!pyr_native_strdict_set(dict, &key, &value, 0, 1, NULL, NULL));
    }
    for (unsigned i = 0; i < 36; ++i) {
        char bytes[8];
        snprintf(bytes, sizeof(bytes), "%u", i);
        PyrKeyView key = ascii(bytes);
        assert(!pyr_native_strdict_delete(dict, &key));
    }
    const PyrStringDict before = *dict;
    const size_t before_live = live;
    const PyrKeyView new_key = ascii("new"), new_value = ascii("new value");
#ifdef PYR_STRREFDICT_COPY_COMPACTION
    // The key succeeds in both cases. The new rows and buckets fail in turn.
    for (size_t attempt = 2; attempt <= 3; ++attempt) {
        fail_at = calls + attempt;
        assert(pyr_native_strdict_set(dict, &new_key, &new_value, 0, 1, NULL, NULL) == 8);
        same_dict(dict, &before);
        assert(live == before_live && pyr_native_strdict_find(dict, &new_key) < 0);
        assert(pyr_native_strdict_next(dict, -1) == 36);
    }
    fail_at = 0;
    assert(!pyr_native_strdict_set(dict, &new_key, &new_value, 0, 1, NULL, NULL));
#else
    fail_at = calls + 1;
    assert(pyr_native_strdict_set(dict, &new_key, &new_value, 0, 1, NULL, NULL) == 8);
    same_dict(dict, &before);
    assert(live == before_live && pyr_native_strdict_next(dict, -1) == 36);
    // Compaction can proceed after preparing the key, without a second allocation.
    fail_at = calls + 2;
    assert(!pyr_native_strdict_set(dict, &new_key, &new_value, 0, 1, NULL, NULL));
    assert(dict->entries == before.entries && dict->buckets == before.buckets);
    assert(calls + 1 == fail_at);
    fail_at = 0;
#endif
    assert(pyr_native_strdict_next(dict, -1) == 0 && pyr_native_strdict_find(dict, &new_key) == 12);
    pyr_native_strdict_drop(dict);
    assert(live == 0);
}

static void singleton_lookup(void) {
    static const unsigned char latin_bytes[] = {0xe9};
    static const unsigned char utf8_bytes[] = {0xc3, 0xa9};
    const PyrKeyView latin = {latin_bytes, 1, 1, 1, NULL};
    const PyrKeyView utf8 = {utf8_bytes, 1, 16, 2, NULL};
    const PyrKeyView differing = {utf8_bytes, 2, 1, 2, NULL};
    const PyrKeyView value = ascii("value"), later = ascii("later");
    PyrStringDict *dict;
    assert(!pyr_native_strdict_new(&dict, 0, 0));
    assert(!pyr_native_strdict_set(dict, &latin, &value, 2, 1, NULL, NULL));
    assert(pyr_native_strdict_find(dict, &utf8) == 0);
    assert(pyr_native_strrefdict_find_static_window(dict, utf8.data, 1, 16, 2) == 0);
    assert(pyr_native_strdict_find(dict, &differing) == -1);
    assert(!pyr_native_strdict_set(dict, &later, &value, 2, 1, NULL, NULL));
    assert(!pyr_native_strdict_delete(dict, &utf8));
    assert(dict->len == 1 && dict->entry_len == 2 && pyr_native_strdict_find(dict, &later) == 1);
    assert(pyr_native_strdict_find(dict, &utf8) == -1);
    pyr_native_strdict_drop(dict);
    assert(!live);
}

#ifndef PYR_STRREFDICT_COPY_COMPACTION
static void remove_and_reuse_last_row(void) {
    PyrStringDict *dict;
    const PyrKeyView a = ascii("a"), b = ascii("b"), c = ascii("c");
    assert(!pyr_native_strdict_new(&dict, 0, 0));
    assert(!pyr_native_strdict_set(dict, &a, &a, 0, 1, NULL, NULL));
    assert(!pyr_native_strdict_set(dict, &b, &b, 0, 1, NULL, NULL));
    const uint64_t occupied = dict->bucket_used;
    assert(!pyr_native_strdict_delete(dict, &b));
    assert(dict->entry_len == 1 && dict->bucket_used == occupied);
    assert(pyr_native_strdict_find(dict, &b) < 0);
    assert(!pyr_native_strdict_set(dict, &c, &c, 0, 1, NULL, NULL));
    assert(pyr_native_strdict_find(dict, &a) == 0);
    assert(pyr_native_strdict_find(dict, &c) == 1);
    assert(pyr_native_strdict_next(dict, 0) == 1 && pyr_native_strdict_next(dict, 1) == -1);
    pyr_native_strdict_drop(dict);
    assert(live == 0);
}

static void optional_hash_cache_allocation_failure(void) {
    PyrStringDict *dict;
    const PyrKeyView key = ascii("cached"), value = ascii("value");
    fail_at = calls + 2; // The descriptor succeeds, then the cached row allocation fails.
    assert(!pyr_native_strdict_new(&dict, 2, 0));
    fail_at = 0;
    assert(dict->live[(dict->entry_cap + 7) / 8] == 0);
    assert(!pyr_native_strdict_set(dict, &key, &value, 0, 1, NULL, NULL));
    assert(pyr_native_strdict_find(dict, &key) == 0);
    pyr_native_strdict_drop(dict);
    assert(live == 0);
}
#endif

#ifdef PYR_STRDICT_PACKED_VALUES
static void adjacent_tail_reinsertion(void) {
    PyrStringDict *dict;
    const PyrKeyView a = ascii("a"), b = ascii("b"), value = ascii("new"), missing = ascii("absent");
    uint64_t shape = value.kind | (value.length << 5) | (value.auxiliary << 34);
    assert(!pyr_native_strdict_new(&dict, 2, 0));
    assert(!pyr_native_strdict_set(dict, &a, &a, 2, 1, NULL, NULL));
    assert(!pyr_native_strdict_set(dict, &b, &b, 2, 1, NULL, NULL));
    assert(!pyr_native_strrefdict_reinsert_tail(dict, a.data, a.length, value.data, shape));
    assert(pyr_native_strdict_find(dict, &a) < 0);
    assert(!pyr_native_strdict_set(dict, &a, &a, 2, 0, NULL, NULL));
    // An owned value uses normal deletion, including its cleanup.
    assert(!pyr_native_strrefdict_reinsert_tail(dict, a.data, a.length, value.data, shape));
    assert(!pyr_native_strdict_set(dict, &a, &a, 2, 1, NULL, NULL));
    int64_t row = pyr_native_strdict_find(dict, &a);
    assert(pyr_native_strdict_next(dict, -1) == 1 && pyr_native_strdict_next(dict, 1) == row);
    const PyrStringDict before = *dict;
    size_t allocations = calls;
    assert(pyr_native_strrefdict_reinsert_tail(dict, a.data, a.length, value.data, shape) == -1);
    assert(pyr_native_strrefdict_reinsert_tail(dict, missing.data, missing.length, value.data, shape) == 14);
    same_dict(dict, &before);
    assert(calls == allocations);
    PyrKeyView out;
    assert(!pyr_native_strrefdict_value(&out, dict, row, 1));
    assert(out.length == value.length && !memcmp(out.data, value.data, out.length));
    pyr_native_strdict_drop(dict);
    assert(live == 0);
}

static void packed_limits(void) {
    PyrStringDict *dict = NULL;
    assert(!pyr_native_strdict_new(&dict, 1, 0));
    const PyrKeyView key = ascii("edge"), value = ascii("kept");
    assert(!pyr_native_strdict_set(dict, &key, &value, 1, 1, NULL, NULL));
    const PyrStringDict before = *dict;
    const size_t before_live = live;
    // Use synthetic carriers only in the raw program-static codec path, which
    // never dereferences the value bytes. Normal MIR verifies these bounds.
    PyrKeyView maximum = value;
    maximum.length = (UINT64_C(1) << 29) - 1;
    maximum.auxiliary = (UINT64_C(1) << 30) - 1;
    assert(!pyr_native_strrefdict_replace(dict, 0, &maximum, 1, NULL));
    PyrKeyView read;
    assert(!pyr_native_strrefdict_value(&read, dict, 0, 1));
    assert(read.length == maximum.length && read.auxiliary == maximum.auxiliary && read.kind == 9);
    const PyrKeyView excess[] = {
        {value.data, maximum.length + 1, 9, 0, NULL},
        {value.data, 1, 9, maximum.auxiliary + 1, NULL},
        {value.data, 1, 32, 1, NULL},
    };
    for (size_t i = 0; i < sizeof(excess) / sizeof(*excess); ++i) {
        assert(pyr_native_strrefdict_replace(dict, 0, excess + i, 1, NULL) == 13);
        same_dict(dict, &before);
        assert(live == before_live);
        assert(!pyr_native_strrefdict_value(&read, dict, 0, 1));
        assert(read.length == maximum.length && read.auxiliary == maximum.auxiliary);
    }
    pyr_native_strdict_drop(dict);
    assert(!live);
}
#endif

typedef struct {
    const unsigned char *data;
    uint64_t length, kind, auxiliary;
} StringView;

typedef struct {
    StringView view;
    void *allocation;
} NativeString;

extern int pyr_native_string_concat_window(NativeString *out,
    const unsigned char *ap, uint64_t al, uint64_t ak, uint64_t ax,
    const unsigned char *bp, uint64_t bl, uint64_t bk, uint64_t bx,
    uint64_t lower, uint64_t upper);

static void concat_slice_failure(void) {
    const PyrKeyView prefix = ascii("left"), suffix = ascii("right");
    for (unsigned stage = 1; stage <= 3; ++stage) {
        NativeString out;
        fail_at = calls + stage;
        int status = pyr_native_string_concat_window(&out,
            prefix.data, prefix.length, prefix.kind, prefix.auxiliary,
            suffix.data, suffix.length, suffix.kind, suffix.auxiliary, 1, 3);
        if (stage == 3) {
            assert(!status && out.view.length == 2 && !memcmp(out.view.data, "ef", 2));
            pyr_native_ref_owner_drop(out.allocation);
        } else {
            assert(status == (stage == 1 ? 8 : 8 + 256) && !out.allocation);
        }
        assert(!live);
    }
    fail_at = 0;
}

int main(void) {
    PyrStringDict *dict;
    const PyrKeyView key = ascii("key"), next = ascii("next"), value = ascii("initial");
    assert(!pyr_native_strdict_new(&dict, 0, 0));
    const PyrStringDict empty = *dict;
    const size_t descriptor_only = live;
    // Value copy, key copy, entries, and buckets can fail independently.
    for (size_t attempt = 1; attempt <= 4; ++attempt) {
        fail_at = calls + attempt;
#ifndef PYR_STRREFDICT_COPY_COMPACTION
        if (attempt == 3) also_fail_at = fail_at + 1; // Deny the uncached retry as well.
#endif
        assert(pyr_native_strdict_set(dict, &key, &value, 0, 0, NULL, NULL) == 8);
        also_fail_at = 0;
        assert(live == descriptor_only);
        same_dict(dict, &empty);
    }
    fail_at = 0;
    assert(!pyr_native_strdict_set(dict, &key, &value, 0, 0, NULL, NULL));
    int64_t row = pyr_native_strdict_find(dict, &key);
    assert(row == 0);
    const PyrStoredStringEntry original = dict->entries[row];
    PyrKeyView held, borrowed;
    assert(!pyr_native_strrefdict_value(&held, dict, row, 0));
    PyrSharedString *root = pyr_shared_string_root(held.owner);
    assert(root && root->owners == 2);
    size_t allocations = calls;
    assert(!pyr_native_strrefdict_value(&borrowed, dict, row, 1));
    assert(borrowed.data == held.data && !borrowed.owner && root->owners == 2 && calls == allocations);

    const PyrStringDict before = *dict;
    root->owners = UINT64_MAX;
    fail_at = calls + 1;
    assert(pyr_native_strdict_set(dict, &key, &held, 0, 0, NULL, NULL) == 8);
    same_dict(dict, &before);
    assert(root->owners == UINT64_MAX && dict->entries[row].value.owner == held.owner);
    root->owners = 2;
    fail_at = 0;

    fail_at = calls + 1;
    assert(pyr_native_strdict_set(dict, &next, &held, 0, 0, NULL, &held.owner) == 8);
    same_dict(dict, &before);
    assert(held.owner && root->owners == 2);
    fail_at = 0;
    // The borrowed key bytes and the moved token may refer to the same root.
    PyrKeyView shared_key = held;
    assert(!pyr_native_strdict_set(dict, &shared_key, &held, 0, 0, NULL, &held.owner));
    assert(!held.owner && root->owners == 2);
    assert(!pyr_native_strdict_set(dict, &key, &next, PYR_STRDICT_PROGRAM_STATIC, 1, NULL, NULL));
    assert(dict->entries[row].owner == original.owner);
    assert(dict->entries[row].data == original.data && root->owners == 1);
    assert(pyr_native_strdict_next(dict, -1) == row);
    row = pyr_native_strdict_find(dict, &shared_key);
    assert(row == 1 && !pyr_native_strrefdict_value(&held, dict, row, 0));
    assert(!pyr_native_strdict_delete(dict, &shared_key));
    // Competing moves of one unique source create exactly one transferred obligation.
    unsigned char *unique = malloc(4);
    assert(unique);
    memcpy(unique, "both", 4);
    PyrKeyView both = {unique, 4, 9, 4, unique};
    void *source = unique;
    assert(!pyr_native_strdict_set(dict, &both, &both, 0, 0, &source, &source));
    assert(!source);
    row = pyr_native_strdict_find(dict, &both);
    assert(dict->entries[row].owner != unique && dict->entries[row].value.owner == unique);
    pyr_native_strdict_drop(dict);
    assert(!memcmp(held.data, value.data, value.length));
    pyr_native_ref_owner_drop(held.owner);
    assert(live == 0);
    compaction_failure();
    singleton_lookup();
#ifndef PYR_STRREFDICT_COPY_COMPACTION
    remove_and_reuse_last_row();
    optional_hash_cache_allocation_failure();
#endif
    concat_slice_failure();
#ifdef PYR_STRDICT_PACKED_VALUES
    packed_limits();
    adjacent_tail_reinsertion();
#endif
    puts("reference dictionary allocation failures, ownership, ordering, and cleanup passed");
}
