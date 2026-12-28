#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "../src/backend/record_owner.h"

#ifdef PYR_DICT_RECORD_VALUES
#include "../src/backend/dict_support.h"
typedef PyrDict TestDict;
#define new_dict pyr_native_dict_new
#define drop_dict pyr_native_dict_drop
#define entry_type PyrDictEntry
static int put_mode(TestDict *d, int key, void *value, unsigned mode, void **move) {
    return pyr_native_dict_set(d, key, value, mode, move);
}
static int erase(TestDict *d, int key) { return pyr_native_dict_delete(d, key, PYR_RECORD_SHARED); }
static int64_t find(TestDict *d, int key) { return pyr_native_dict_find(d, key); }
#else
#include "../src/backend/strdict_support.h"
typedef PyrStringDict TestDict;
#define new_dict pyr_native_strdict_new
#define drop_dict pyr_native_strdict_drop
#define entry_type PyrStoredStringEntry
static unsigned char keys[100][4];
static PyrKeyView view(int key) {
    return (PyrKeyView){keys[key], 2, 9, 2, NULL};
}
static int put_mode(TestDict *d, int key, void *value, unsigned mode, void **move) {
    PyrKeyView k = view(key);
    return pyr_native_strdict_set(d, &k, value, 1, NULL, mode, move);
}
static int erase(TestDict *d, int key) {
    PyrKeyView k = view(key);
    return pyr_native_strdict_delete(d, &k, PYR_RECORD_SHARED);
}
static int64_t find(TestDict *d, int key) {
    PyrKeyView k = view(key);
    return pyr_native_strdict_find(d, &k);
}

static void verify_short_record_lookup(void) {
    unsigned char text[96][8];
    int records[96];
    TestDict *dict;
    assert(!new_dict(&dict, 0, 0));
    for (unsigned i = 0; i < 96; ++i) {
        const size_t width = 4 + i % 5;
        assert(snprintf((char *)text[i], sizeof(text[i]), "%02x", i) == 2);
        for (size_t j = 2; j < width; ++j) text[i][j] = (unsigned char)('a' + j);
        const PyrKeyView key = {text[i], width, 9, width, NULL};
        assert(!pyr_native_strdict_set(dict, &key, &records[i], 1, NULL, PYR_RECORD_BORROWED, NULL));
    }
    const unsigned char utf8[] = {'x', 'y', 0xc3, 0xa9, 'z', 'w'};
    const unsigned char latin1[] = {'x', 'y', 0xe9, 'z', 'w'};
    const PyrKeyView first = {utf8, 5, 16, sizeof(utf8), NULL};
    const PyrKeyView cross = {latin1, 5, 1, sizeof(latin1), NULL};
    int marker = 12;
    assert(!pyr_native_strdict_set(dict, &first, &marker, 1, NULL, PYR_RECORD_BORROWED, NULL));
    const int64_t mixed = pyr_native_strdict_find_parts(dict, cross.data, cross.length, cross.kind, cross.auxiliary);
    assert(mixed >= 0 && dict->entries[mixed].value == &marker);
    for (unsigned i = 0; i < 96; i += 2) {
        const size_t width = 4 + i % 5;
        const PyrKeyView key = {text[i], width, 9, width, NULL};
        assert(!pyr_native_strdict_delete(dict, &key, PYR_RECORD_BORROWED));
    }
    for (unsigned i = 0; i < 96; ++i) {
        const size_t width = 4 + i % 5;
        const PyrKeyView key = {text[i], width, 9, width, NULL};
        const int64_t hit = pyr_native_strdict_find_parts(dict, text[i], width, 9, width);
        assert(hit == pyr_native_strdict_find(dict, &key));
        assert(hit == pyr_native_strdict_find_static_parts(dict, text[i], width, 9, width));
        if (i % 2) {
            assert(hit >= 0 && dict->entries[hit].value == &records[i]);
        } else {
            assert(hit < 0);
        }
    }
    drop_dict(dict, PYR_RECORD_BORROWED);
}
#endif

static int put(TestDict *d, int key, void *value) {
    return put_mode(d, key, value, PYR_RECORD_SHARED, NULL);
}

#ifdef PYR_RECORD_DICT_MEASURE
static unsigned events[PYR_RECORD_EVENT_UNIQUE_FREE + 1];
void pyr_record_dict_event(unsigned event) { ++events[event]; }
#endif

typedef struct {
    uint64_t owners;
    int64_t payload;
} Record;

static unsigned remaining;
void *__real_malloc(size_t bytes);
void *__real_calloc(size_t count, size_t bytes);

void *__wrap_malloc(size_t bytes) {
    return remaining && --remaining == 0 ? NULL : __real_malloc(bytes);
}

void *__wrap_calloc(size_t count, size_t bytes) {
    return remaining && --remaining == 0 ? NULL : __real_calloc(count, bytes);
}

int main(void) {
    assert(sizeof(TestDict) == 64);
    assert(sizeof(((entry_type *)0)->value) == sizeof(void *));
#ifdef PYR_DICT_RECORD_VALUES
    assert(sizeof(entry_type) == 16 && offsetof(entry_type, value) == 8);
#else
    assert(sizeof(entry_type) == 32 && offsetof(entry_type, value) == 24);
    for (int i = 0; i < 100; ++i) {
        assert(snprintf((char *)keys[i], sizeof(keys[i]), "%02d", i) == 2);
    }
#endif
    Record *first = malloc(sizeof(*first));
    Record *second = malloc(sizeof(*second));
    assert(first && second);
    *first = (Record){1, 5};
    *second = (Record){1, 7};
    TestDict *dict;
    assert(!new_dict(&dict, 0, 0));
    for (int i = 0; i < 80; ++i) assert(!put(dict, i, &first->payload));
    for (int i = 0; i < 63; ++i) assert(!erase(dict, i));
    assert(dict->len == 17 && first->owners == 18);

    entry_type *entries = dict->entries;
    uint32_t *buckets = dict->buckets;
    void *live = dict->live;
    for (unsigned failure = 1; failure <= 2; ++failure) {
        remaining = failure;
        assert(put(dict, 91, &second->payload) != 0);
        assert(!remaining && dict->len == 17 && dict->entry_len == 80);
        assert(dict->entries == entries && dict->buckets == buckets && dict->live == live);
        assert(first->owners == 18 && second->owners == 1);
        assert(find(dict, 91) < 0 && find(dict, 63) == 63);
        assert(dict->entries[63].value == &first->payload);
    }

    second->owners = UINT64_MAX;
    assert(put(dict, 63, &second->payload) != 0);
    assert(put(dict, 91, &second->payload) != 0);
    assert(second->owners == UINT64_MAX && dict->entries[63].value == &first->payload);
    second->owners = 1;
#ifndef PYR_DICT_RECORD_VALUES
    PyrKeyView dynamic_key = view(92);
    remaining = 1;
    assert(pyr_native_strdict_set(dict, &dynamic_key, &second->payload, 0, NULL, PYR_RECORD_SHARED, NULL) != 0);
    assert(!remaining && second->owners == 1 && find(dict, 92) < 0);
#endif
    assert(!put(dict, 91, &second->payload));
    assert(dict->entry_len == 18 && find(dict, 63) == 0 && find(dict, 91) == 17);
    assert(first->owners == 18 && second->owners == 2);
    assert(dict->entries[0].value == &first->payload);
    assert(!put(dict, 63, &first->payload) && first->owners == 18);
    assert(!put(dict, 63, &second->payload) && first->owners == 17 && second->owners == 3);
    drop_dict(dict, PYR_RECORD_SHARED);
    assert(first->owners == 1 && second->owners == 1);
#ifdef PYR_RECORD_DICT_MEASURE
    assert(events[PYR_RECORD_EVENT_RETAIN] == events[PYR_RECORD_EVENT_RELEASE]);
    printf("shared retain=%u release=%u\n", events[PYR_RECORD_EVENT_RETAIN], events[PYR_RECORD_EVENT_RELEASE]);
    unsigned prior_rc = events[PYR_RECORD_EVENT_RETAIN] + events[PYR_RECORD_EVENT_RELEASE];
#endif

    int64_t external = 19;
    assert(!new_dict(&dict, 0, 0));
    assert(!put_mode(dict, 0, &external, PYR_RECORD_BORROWED, NULL));
    assert(!put_mode(dict, 1, &external, PYR_RECORD_BORROWED, NULL));
    assert(dict->entries[0].value == &external && dict->entries[1].value == &external);
    drop_dict(dict, PYR_RECORD_BORROWED);
    assert(external == 19);

    assert(!new_dict(&dict, 0, 0));
    void *unique = malloc(sizeof(int64_t));
    assert(unique);
    *(int64_t *)unique = 23;
    remaining = 1;
    assert(put_mode(dict, 0, unique, PYR_RECORD_OWNED, &unique) != 0);
    assert(unique && *(int64_t *)unique == 23 && dict->len == 0);
    assert(!put_mode(dict, 0, unique, PYR_RECORD_OWNED, &unique));
    assert(!unique && *(int64_t *)dict->entries[0].value == 23);
    drop_dict(dict, PYR_RECORD_OWNED);
#ifdef PYR_RECORD_DICT_MEASURE
    assert(events[PYR_RECORD_EVENT_RETAIN] + events[PYR_RECORD_EVENT_RELEASE] == prior_rc);
    assert(events[PYR_RECORD_EVENT_BORROW] == 2 && events[PYR_RECORD_EVENT_MOVE] == 1
           && events[PYR_RECORD_EVENT_UNIQUE_FREE] == 1);
    puts("borrowed retain=0 release=0; owned retain=0 release=0 move=1 free=1");
#endif
    free(first);
    free(second);
#ifndef PYR_DICT_RECORD_VALUES
    verify_short_record_lookup();
    puts("short UTF-8, cross-width and tombstone lookups passed");
#endif
}
