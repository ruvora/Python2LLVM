#include "../src/backend/siphash.h"
#include "../src/backend/strdict_support.h"

#include <assert.h>
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>

static unsigned allocations, frees, fail_at, seed_calls;
static unsigned seed_selector;
static int seed_failure;
static unsigned char test_seed[16];
static size_t test_seed_bytes;

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void __real_free(void *);

void *__wrap_malloc(size_t size) {
    if (--fail_at == 0) return NULL;
    void *out = __real_malloc(size);
    allocations += out != NULL;
    return out;
}

void *__wrap_calloc(size_t n, size_t size) {
    if (--fail_at == 0) return NULL;
    void *out = __real_calloc(n, size);
    allocations += out != NULL;
    return out;
}

void __wrap_free(void *ptr) {
    frees += ptr != NULL;
    __real_free(ptr);
}

ssize_t __wrap_getrandom(void *out, size_t n, unsigned flags) {
    assert(!flags);
    if (seed_failure) {
        errno = EIO;
        return -1;
    }
    if (++seed_calls == 1) {
        errno = EINTR;
        return -1;
    }
    size_t chunk = n < 5 ? n : 5;
    for (size_t i = 0; i < chunk; ++i) {
        unsigned char byte = (unsigned char)(seed_calls * 9 + i + seed_selector);
        ((unsigned char *)out)[i] = byte;
        test_seed[test_seed_bytes++] = byte;
    }
    return (ssize_t)chunk;
}

static void test_vectors(void) {
    static const uint64_t expected[] = {
        UINT64_C(0x726fdb47dd0e0e31), UINT64_C(0x74f839c593dc67fd),
        UINT64_C(0x0d6c8009d9a94f5a), UINT64_C(0x85676696d7fb7e2d),
        UINT64_C(0xcf2794e0277187b7), UINT64_C(0x18765564cd99a68d),
        UINT64_C(0xcbc9466e58fee3ce), UINT64_C(0xab0200f58b01d137),
        UINT64_C(0x93f5f5799a932462), UINT64_C(0x9e0082df0ba9e4b0),
        UINT64_C(0x7a5dbbc594ddb9f3), UINT64_C(0xf4b32f46226bada7),
        UINT64_C(0x751e8fbc860ee5fb), UINT64_C(0x14ea5627c0843d90),
        UINT64_C(0xf723ca908e7af2ee), UINT64_C(0xa129ca6149be45e5)
    };
    unsigned char input[sizeof(expected) / sizeof(expected[0])];
    for (size_t n = 0; n < sizeof(input); ++n) input[n] = (unsigned char)n;
    for (size_t n = 0; n < sizeof(input); ++n) {
        for (size_t cut = 0; cut <= n; ++cut) {
            PyrSipHash hash = pyr_sip_new(UINT64_C(0x0706050403020100), UINT64_C(0x0f0e0d0c0b0a0908));
            pyr_sip_write(&hash, input, cut);
            pyr_sip_write(&hash, input + cut, n - cut);
            assert(pyr_sip_finish(&hash) == expected[n]);
        }
        PyrSipHash hash = pyr_sip_new(UINT64_C(0x0706050403020100), UINT64_C(0x0f0e0d0c0b0a0908));
        for (size_t i = 0; i < n; ++i) pyr_sip_write(&hash, input + i, 1);
        assert(pyr_sip_finish(&hash) == expected[n]);
    }
}

static PyrKeyView utf8(const char *text, uint64_t points, uint64_t bytes) {
    return (PyrKeyView){(const unsigned char *)text, points, 16, bytes, NULL};
}

static void test_prepare_failure(void) {
    PyrStringDict *dict = NULL;
    assert(pyr_native_strdict_new(&dict, 0, 0) == 0);
    PyrKeyView key = utf8("borrowed", 8, 8);
    for (unsigned failure = 1; failure <= 3; ++failure) {
        const unsigned old_allocations = allocations, old_frees = frees;
        fail_at = failure;
        assert(pyr_native_strdict_set(dict, &key, 7, 0, NULL) == 8);
        assert(!dict->len && !dict->entry_len && !dict->entries && !dict->live && !dict->buckets);
        assert(allocations - old_allocations == failure - 1);
        assert(frees - old_frees == failure - 1);
    }
    fail_at = UINT_MAX;
    assert(pyr_native_strdict_set(dict, &key, 7, 0, NULL) == 0);
    assert(pyr_native_strdict_find(dict, &key) == 0);
    pyr_native_strdict_drop(dict);
    assert(allocations == frees);
}

static void test_indexed_slice(void) {
    static const uint32_t offsets[] = {0, 64};
    static const uint64_t offsets64[] = {0, 64};
    unsigned char body[69];
    memset(body, 'A', 64);
    memcpy(body + 64, "\xc3\xa9\0a", 4);
    body[68] = 'Z';
    struct {
        const unsigned char *body;
        const void *offsets;
        uint64_t points, bytes, offset_width;
    } root = {body, offsets, 68, sizeof(body), 4};
    PyrKeyView slice = {(const unsigned char *)&root, 3, 17, 64, NULL};
    PyrKeyView direct = utf8("\xc3\xa9\0a", 3, 4);
    PyrStringDict *dict = NULL;
    assert(pyr_native_strdict_new(&dict, 1, 0) == 0);
    assert(pyr_native_strdict_set(dict, &slice, 15, 0, NULL) == 0);
    assert(pyr_native_strdict_find(dict, &direct) == 0);
    root.offsets = offsets64;
    root.offset_width = 8;
    assert(pyr_native_strdict_find(dict, &slice) == 0);
    pyr_native_strdict_drop(dict);
    assert(allocations == frees);
}

static void test_collisions(void) {
    PyrStringDict *dict = NULL;
    assert(test_seed_bytes == sizeof(test_seed));
    uint64_t key0, key1;
    memcpy(&key0, test_seed, sizeof(key0));
    memcpy(&key1, test_seed + sizeof(key0), sizeof(key1));
    assert(pyr_native_strdict_new(&dict, 20, 0) == 0 && dict->bucket_cap == 32);
    char keys[12][32];
    PyrKeyView views[12];
    unsigned count = 0;
    for (unsigned number = 0; count < 12 && number < 10000; ++number) {
        size_t bytes = (size_t)snprintf(keys[count], sizeof(keys[count]), "fixture-%u", number);
        PyrSipHash hash = pyr_sip_new(key0, key1);
        pyr_sip_write(&hash, (const unsigned char *)keys[count], bytes);
        if ((pyr_sip_finish(&hash) & 31) != 0) continue;
        views[count] = utf8(keys[count], bytes, bytes);
        assert(pyr_native_strdict_set(dict, &views[count], count, 1, NULL) == 0);
        ++count;
    }
    assert(count == 12 && dict->buckets[0] == 1);
    assert(pyr_native_strdict_delete(dict, &views[0]) == 0);
    for (unsigned i = 1; i < count; ++i) {
        assert(pyr_native_strdict_find(dict, &views[i]) == i);
    }
    assert(pyr_native_strdict_set(dict, &views[2], 22, 1, NULL) == 0);
    assert(dict->len == 11 && dict->entries[2].value == 22);
    assert(pyr_native_strdict_set(dict, &views[0], 99, 1, NULL) == 0);
    assert(pyr_native_strdict_find(dict, &views[0]) == 12);
    pyr_native_strdict_drop(dict);
    assert(allocations == frees);
}

static void test_optional_cache(void) {
    char keys[131][24];
    PyrKeyView views[131];
    for (unsigned i = 0; i < 131; ++i) {
        size_t n = (size_t)snprintf(keys[i], sizeof(keys[i]), "cache-key-%04u", i);
        views[i] = utf8(keys[i], n, n);
    }
    PyrStringDict *dict = NULL;
    assert(pyr_native_strdict_new(&dict, 0, 0) == 0);
    for (unsigned i = 0; i < 64; ++i) {
        assert(pyr_native_strdict_set(dict, &views[i], i, 1, NULL) == 0);
    }
    assert(dict->entry_cap == 64);
    fail_at = 1;
    assert(pyr_native_strdict_set(dict, &views[64], 64, 1, NULL) == 0);
    assert(dict->entry_cap == 128 && dict->live[16] == 0);
    fail_at = UINT_MAX;
    for (unsigned i = 65; i < 129; ++i) {
        assert(pyr_native_strdict_set(dict, &views[i], i, 1, NULL) == 0);
    }
    assert(dict->entry_cap == 256 && dict->live[32] == 1);
    for (unsigned i = 0; i < 70; ++i) {
        assert(pyr_native_strdict_find(dict, &views[i]) == i);
        assert(pyr_native_strdict_delete(dict, &views[i]) == 0);
    }
    const PyrStringDict before = *dict;
    fail_at = 2;
    assert(pyr_native_strdict_set(dict, &views[129], 129, 1, NULL) == 8);
    assert(dict->entries == before.entries && dict->buckets == before.buckets && dict->len == before.len);
    fail_at = UINT_MAX;
    assert(pyr_native_strdict_set(dict, &views[129], 129, 1, NULL) == 0);
    assert(dict->entry_len == 60 && dict->live[32] == 1);
    for (unsigned i = 70; i < 130; ++i) {
        int64_t row = pyr_native_strdict_find(dict, &views[i]);
        assert(row >= 0 && dict->entries[row].value == i);
    }
    pyr_native_strdict_drop(dict);
    assert(allocations == frees);
}

static void test_static_query_ranges(void) {
    static const char root[] =
        "abcdefghijklmnopqrstuvwxyz/ABCDEFGHIJKLMNOPQRSTUVWXYZ/"
        "0123456789/abcdefghijklmnopqrstuvwxyz/ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const PyrKeyView first = utf8(root, 80, 80);
    const PyrKeyView shorter = utf8(root, 79, 79);
    const PyrKeyView shifted = utf8(root + 1, 80, 80);
    for (unsigned round = 0; round < 2; ++round) {
        PyrStringDict *dict = NULL;
        assert(pyr_native_strdict_new(&dict, 0, 0) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, first.data, 80, 16, 80) == -1);
        assert(pyr_native_strdict_set(dict, &first, 1, PYR_STRDICT_PROGRAM_STATIC, NULL) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, shorter.data, 79, 16, 79) == -1);
        assert(pyr_native_strdict_find_static_parts(dict, shifted.data, 80, 16, 80) == -1);
        assert(pyr_native_strdict_set(dict, &shorter, 2, PYR_STRDICT_PROGRAM_STATIC, NULL) == 0);
        assert(pyr_native_strdict_set(dict, &shifted, 3, PYR_STRDICT_PROGRAM_STATIC, NULL) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, first.data, 80, 16, 80) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, shorter.data, 79, 16, 79) == 1);
        assert(pyr_native_strdict_delete(dict, &first) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, first.data, 80, 16, 80) == -1);
        assert(pyr_native_strdict_set(dict, &first, 4, PYR_STRDICT_PROGRAM_STATIC, NULL) == 0);
        assert(pyr_native_strdict_find_static_parts(dict, first.data, 80, 16, 80) == 3);
        pyr_native_strdict_drop(dict);
    }
    assert(allocations == frees);
}

static void test_reused_dynamic_range(void) {
    char stack[80];
    char *heap = __wrap_malloc(sizeof(stack));
    for (unsigned round = 0; round < 32; ++round) {
        memset(stack, 'A' + (round % 26), sizeof(stack));
        memcpy(heap, stack, sizeof(stack));
        heap[0] = '0' + (round % 10);
        PyrKeyView borrowed = utf8(stack, sizeof(stack), sizeof(stack));
        PyrKeyView dynamic = utf8(heap, sizeof(stack), sizeof(stack));
        PyrStringDict *dict = NULL;
        assert(pyr_native_strdict_new(&dict, 0, 0) == 0);
        assert(pyr_native_strdict_set(dict, &borrowed, 11, 1, NULL) == 0);
        assert(pyr_native_strdict_set(dict, &dynamic, 22, 0, NULL) == 0);
        assert(pyr_native_strdict_find(dict, &borrowed) == 0);
        assert(pyr_native_strdict_find_parts(dict, dynamic.data, 80, 16, 80) == 1);
        pyr_native_strdict_drop(dict);
    }
    __wrap_free(heap);
    assert(allocations == frees);
}

static void test_dictionary(void) {
    PyrStringDict *dict = NULL;
    seed_failure = 1;
    assert(pyr_native_strdict_new(&dict, 0, 0) == 15 && !dict && allocations == 0);
    seed_failure = 0;
    assert(pyr_native_strdict_new(&dict, 0, 1) == 0 && seed_calls > 1);
    pyr_native_strdict_retain(dict);
    pyr_native_strdict_release(dict);

    const unsigned char latin[] = {0xe9, 0, 'a'};
    PyrKeyView latin_key = {latin, 3, 1, 3, NULL};
    PyrKeyView unicode = utf8("\xc3\xa9\0a", 3, 4);
    assert(pyr_native_strdict_set(dict, &latin_key, 12, 1, NULL) == 0);
    assert(pyr_native_strdict_find(dict, &unicode) == 0);
    assert(pyr_native_strdict_set(dict, &unicode, 16, 0, NULL) == 0 && dict->entries[0].value == 16);
    assert(dict->len == 1 && dict->entries[0].data == latin);

    void *token = __wrap_malloc(7);
    memcpy(token, "dynamic", 7);
    PyrKeyView dynamic = utf8(token, 7, 7);
    dynamic.owner = token;
    assert(pyr_native_strdict_set(dict, &dynamic, 20, 0, &token) == 0 && !token);
    PyrKeyView held = dynamic;
    fail_at = 1;
    assert(pyr_native_strdict_key(&held, dict, 1) == 8);
    assert(!held.data && !held.length && !held.kind && !held.auxiliary && !held.owner);
    assert(pyr_native_strdict_find(dict, &dynamic) == 1);
    fail_at = UINT_MAX;
    assert(pyr_native_strdict_key(&held, dict, 1) == 0 && held.owner);
    assert(pyr_native_strdict_delete(dict, &dynamic) == 0);
    assert(memcmp(held.data, "dynamic", 7) == 0);
    __wrap_free(held.owner);

    void *unpublished = __wrap_malloc(3);
    memcpy(unpublished, "next", 3);
    PyrKeyView next = utf8(unpublished, 3, 3);
    PyrKeyView keys[] = {utf8("2", 1, 1), utf8("3", 1, 1)};
    for (unsigned i = 0; i < 2; ++i) assert(pyr_native_strdict_set(dict, &keys[i], i, 1, NULL) == 0);
    const PyrStringDict before = *dict;
    fail_at = 1;
    assert(pyr_native_strdict_set(dict, &next, 99, 0, &unpublished) == 8 && unpublished);
    assert(dict->entries == before.entries && dict->buckets == before.buckets && dict->len == before.len);
    assert(pyr_native_strdict_find(dict, &unicode) == 0 && dict->entries[0].value == 16);
    fail_at = UINT_MAX;
    assert(pyr_native_strdict_set(dict, &next, 99, 0, &unpublished) == 0 && !unpublished);
    assert(pyr_native_strdict_delete(dict, &unicode) == 0);
    assert(pyr_native_strdict_set(dict, &unicode, 77, 1, NULL) == 0);
    assert(pyr_native_strdict_find(dict, &latin_key) == (int64_t)dict->entry_len - 1);
    pyr_native_strdict_release(dict);
    assert(allocations == frees);
}

int main(int argc, char **argv) {
    fail_at = UINT_MAX;
    seed_selector = argc > 1 ? (unsigned)atoi(argv[1]) : 0;
    test_vectors();
    test_dictionary();
    test_prepare_failure();
    test_indexed_slice();
    test_collisions();
    test_optional_cache();
    test_static_query_ranges();
    test_reused_dynamic_range();
}
