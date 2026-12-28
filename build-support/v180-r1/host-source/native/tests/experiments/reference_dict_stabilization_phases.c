/* Independent CPU stages for the reference table. Not a release benchmark. */
#define PYR_STRDICT_REFERENCE_VALUES
#include "../../src/backend/strdict_support.c"

#include <assert.h>
#include <inttypes.h>
#include <time.h>

static const unsigned char narrow[] = {0xe9};
static const unsigned char utf8[] = {0xc3, 0xa9, 0xc3, 0xa9, 0xc3, 0xa9, 0xc3, 0xa9};
static const PyrKeyView value = {(const unsigned char *)"value", 5, ASCII, 5, NULL};

static uint64_t cpu_ns(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts) == 0);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static __attribute__((noinline)) uint64_t stage(const PyrStringDict *dict,
        const PyrKeyView *query, uint64_t code, unsigned mode) {
    switch (mode) {
    case 0: {
        DirectKey view = direct(query);
        return view.count + (uintptr_t)view.data;
    }
    case 1: return hash(direct(query));
    case 2: return hash_static(direct(query), 0);
    case 3: return (uint64_t)search(dict, direct(query), code).row + 1;
    case 4: return equal(stored(&dict->entries[0]), direct(query));
    case 5: {
        PyrKeyView result;
        assert(!pyr_native_strrefdict_value(&result, dict, 0, 1));
        return result.length;
    }
    default: return (uint64_t)pyr_native_strrefdict_find(dict, query) + 1;
    }
}

static __attribute__((noinline)) int missing_payload(PyrKeyView *out,
        const PyrStringDict *dict, const PyrKeyView *key) {
    if (pyr_native_strdict_find(dict, key) >= 0) return 0;
    *out = *key;
    return STRING_KEY_ERROR;
}

static __attribute__((noinline)) uint64_t consume_payload(const PyrKeyView *payload, unsigned line) {
    return line + payload->length + payload->data[payload->auxiliary - 1];
}

static void lookup_phases(void) {
    static const unsigned char missing_text[] = "absent!";
    const PyrKeyView missing = {missing_text, sizeof(missing_text) - 1, ASCII, sizeof(missing_text) - 1, NULL};
    const PyrKeyView key = {narrow, 1, 1, 1, NULL};
    PyrStringDict *dict;
    assert(!pyr_native_strdict_new(&dict, 1, 0));
    assert(!pyr_native_strdict_set(dict, &key, &value, 2, 1, NULL, NULL));
    PyrKeyView queries[4];
    uint64_t codes[4];
    for (unsigned i = 0; i < 4; ++i) {
        queries[i] = (PyrKeyView){utf8 + i * 2, 1, UTF8, 2, NULL};
        codes[i] = hash_static(direct(&queries[i]), 1);
        assert(codes[i] == hash(direct(&key)));
    }
    const char *names[] = {"normalize_view", "hash", "memo_read", "prehashed_hit",
                           "cross_equal", "borrow_value", "missing_lookup"};
    for (unsigned mode = 0; mode < 7; ++mode) {
        uint64_t checksum = 0;
        const uint64_t repetitions = 4000000;
        uint64_t start = cpu_ns();
        for (uint64_t i = 0; i < repetitions; ++i) {
            unsigned index = i & 3;
            checksum += stage(dict, mode == 6 ? &missing : &queries[index], codes[index], mode);
        }
        printf("%s,%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n", names[mode],
               repetitions, cpu_ns() - start, checksum);
    }
    uint64_t checksum = 0;
    const uint64_t repetitions = 4000000;
    uint64_t start = cpu_ns();
    for (uint64_t i = 0; i < repetitions; ++i) {
        PyrKeyView payload;
        assert(missing_payload(&payload, dict, &missing) == STRING_KEY_ERROR);
        checksum += consume_payload(&payload, 6);
    }
    assert(checksum == consume_payload(&missing, 6) * repetitions);
    printf("missing_lookup_and_consume_static_payload,%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n",
           repetitions, cpu_ns() - start, checksum);
    pyr_native_strdict_drop(dict);
}

static void mutation_phases(void) {
    enum { tables = 1024, rows = 64 };
    PyrStringDict *dicts[tables];
    unsigned char key_bytes[rows][2];
    PyrKeyView keys[rows];
    for (unsigned i = 0; i < rows; ++i) {
        key_bytes[i][0] = 'a' + i / 16;
        key_bytes[i][1] = 'a' + i % 16;
        keys[i] = (PyrKeyView){key_bytes[i], 2, ASCII, 2, NULL};
    }
    for (unsigned i = 0; i < tables; ++i) {
        assert(!pyr_native_strdict_new(&dicts[i], rows, 0));
        for (unsigned k = 0; k < rows; ++k)
            assert(!pyr_native_strdict_set(dicts[i], &keys[k], &value, 1, 1, NULL, NULL));
    }
    uint64_t start = cpu_ns();
    for (unsigned i = 0; i < tables; ++i)
        for (unsigned k = 0; k < rows; k += 2) assert(!pyr_native_strdict_delete(dicts[i], &keys[k]));
    printf("delete,%u,%" PRIu64 ",0\n", tables * rows / 2, cpu_ns() - start);
    uint64_t visited = 0;
    start = cpu_ns();
    for (unsigned i = 0; i < tables; ++i)
        for (int64_t row = -1; (row = pyr_native_strdict_next(dicts[i], row)) >= 0;) {
            assert(!pyr_native_strrefdict_replace(dicts[i], row, &value, 1, NULL));
            ++visited;
        }
    assert(visited == tables * rows / 2);
    printf("sparse_iteration_replace,%" PRIu64 ",%" PRIu64 ",0\n", visited, cpu_ns() - start);
    start = cpu_ns();
    for (unsigned i = 0; i < tables; ++i) assert(!reserve(dicts[i], 0, 0, 1));
    printf("rehash,%u,%" PRIu64 ",0\n", tables, cpu_ns() - start);
    start = cpu_ns();
    for (unsigned i = 0; i < tables; ++i) assert(!reserve(dicts[i], 0, 1, 1));
    printf("compact_rehash,%u,%" PRIu64 ",0\n", tables, cpu_ns() - start);
    start = cpu_ns();
    for (unsigned i = 0; i < tables; ++i)
        for (unsigned k = 0; k < rows; k += 2)
            assert(!pyr_native_strdict_set(dicts[i], &keys[k], &value, 1, 1, NULL, NULL));
    printf("reinsert,%u,%" PRIu64 ",0\n", tables * rows / 2, cpu_ns() - start);
    for (unsigned i = 0; i < tables; ++i) {
        assert(dicts[i]->len == rows && pyr_native_strdict_next(dicts[i], -1) == 0);
        assert(pyr_native_strdict_find(dicts[i], &keys[1]) == 0);
        assert(pyr_native_strdict_find(dicts[i], &keys[0]) == rows / 2);
        pyr_native_strdict_drop(dicts[i]);
    }
}

int main(void) {
    puts("stage,operations,cpu_ns,checksum");
    lookup_phases();
    mutation_phases();
    return 0;
}
