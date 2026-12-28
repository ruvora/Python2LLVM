/* White-box cache contracts and cold/warm CPU measurements. */
#include "../../src/backend/strdict_support.c"
#include <assert.h>
#include <inttypes.h>
#include <pthread.h>
#include <time.h>

enum { KEY_BYTES = 1920, KEYS = 64, WINDOWS = STATIC_HASH_SLOTS + 1, ROUNDS = 512 };
static unsigned char body[KEY_BYTES + WINDOWS];

static uint64_t cpu_ns(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static PyrKeyView window(unsigned i) {
    return (PyrKeyView){body + i, KEY_BYTES, ASCII, KEY_BYTES, NULL};
}

static int64_t find_static(const PyrStringDict *dict, PyrKeyView key) {
    return pyr_native_strdict_find_static_parts(dict, key.data, key.length, key.kind, key.auxiliary);
}

static void test_representation_hash(void) {
    for (unsigned length = 0; length <= 80; ++length) {
        PyrSipHash reference = pyr_sip_new(seed[0], seed[1]);
        for (unsigned i = 0; i < length; ++i) pyr_sip_write(&reference, body + i, 1);
        uint64_t code = pyr_sip_finish(&reference);
        assert(hash((DirectKey){body, length, 0}) == code);
        assert(hash((DirectKey){body, length, 1}) == code);
    }
    static const unsigned char latin[] = {0xe9, 0};
    static const unsigned char utf8[] = {0xc3, 0xa9, 0};
    assert(hash((DirectKey){latin, sizeof(latin), 1}) == hash((DirectKey){utf8, sizeof(utf8), 0}));
}

static PyrStringDict *fill(unsigned count) {
    PyrStringDict *dict;
    assert(pyr_native_strdict_new(&dict, count, 0) == 0);
    for (unsigned i = 0; i < count; ++i) {
        PyrKeyView view = window(i);
        assert(pyr_native_strdict_set(dict, &view, i, PYR_STRDICT_PROGRAM_STATIC, NULL) == 0);
        assert(dict->len == i + 1);
    }
    return dict;
}

static void *verify_thread(void *unused) {
    (void)unused;
    for (unsigned i = 0; i < STATIC_HASH_SLOTS; ++i) assert(!static_hashes[i].data);
    PyrStringDict *dict = fill(1);
    assert(find_static(dict, window(0)) == 0);
    pyr_native_strdict_drop(dict);
    return NULL;
}

static void test_replacement(void) {
    PyrStringDict *dict = fill(WINDOWS);
    unsigned evicted = 0, populated = 0;
    for (unsigned i = 0; i < STATIC_HASH_SLOTS; ++i) populated += !!static_hashes[i].data;
    StaticHash before[STATIC_HASH_SLOTS];
    memcpy(before, static_hashes, sizeof(before));
    for (unsigned i = 0; i < WINDOWS; ++i) {
        PyrKeyView view = window(i);
        int found = 0;
        for (unsigned slot = 0; slot < STATIC_HASH_SLOTS; ++slot)
            found |= static_hashes[slot].data == view.data;
        evicted += !found;
        assert(find_static(dict, view) == i);
    }
    assert(evicted && evicted + populated == WINDOWS);
    assert(!memcmp(before, static_hashes, sizeof(before)));
    pthread_t thread;
    assert(!pthread_create(&thread, NULL, verify_thread, NULL));
    assert(!pthread_join(thread, NULL));
    assert(!memcmp(before, static_hashes, sizeof(before)));
    pyr_native_strdict_drop(dict);
}

static uint64_t time_static(int cold) {
    uint64_t elapsed = 0;
    if (!cold) pyr_native_strdict_drop(fill(KEYS));
    for (unsigned r = 0; r < ROUNDS; ++r) {
        if (cold) memset(static_hashes, 0, sizeof(static_hashes));
        uint64_t start = cpu_ns();
        PyrStringDict *dict = fill(KEYS);
        for (unsigned i = 0; i < KEYS; ++i) assert(find_static(dict, window(i)) == i);
        pyr_native_strdict_drop(dict);
        elapsed += cpu_ns() - start;
    }
    return elapsed;
}

static uint64_t time_dynamic(int construct) {
    PyrStringDict *dict = fill(KEYS);
    unsigned char *buffers = malloc(KEYS * KEY_BYTES);
    assert(buffers);
    for (unsigned i = 0; i < KEYS; ++i) memcpy(buffers + i * KEY_BYTES, body + i, KEY_BYTES);
    uint64_t start = cpu_ns();
    for (unsigned r = 0; r < ROUNDS; ++r) {
        for (unsigned i = 0; i < KEYS; ++i) {
            unsigned char *p = buffers + i * KEY_BYTES;
            if (construct) {
                p = malloc(KEY_BYTES);
                assert(p);
                memcpy(p, body + i, KEY_BYTES);
            }
            assert(pyr_native_strdict_find_parts(dict, p, KEY_BYTES, ASCII, KEY_BYTES) == i);
            if (construct) free(p);
        }
    }
    uint64_t elapsed = cpu_ns() - start;
    free(buffers);
    pyr_native_strdict_drop(dict);
    return elapsed;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    unsigned scenario = (unsigned)strtoul(argv[1], NULL, 10);
    seed[0] = UINT64_C(0x74b2a0c3d3a8110d) + scenario;
    seed[1] = UINT64_C(0x2a55833528fe1cd7) - scenario;
    seeded = 1;
    uint32_t state = 17;
    for (unsigned i = 0; i < sizeof(body); ++i) {
        state = state * UINT32_C(1664525) + UINT32_C(1013904223);
        body[i] = (unsigned char)(' ' + (state >> 24) % 90);
    }
    test_representation_hash();
    test_replacement();
    uint64_t cold, warm;
    if (scenario % 2) {
        warm = time_static(0);
        cold = time_static(1);
    } else {
        cold = time_static(1);
        warm = time_static(0);
    }
    uint64_t dynamic = time_dynamic(0), constructed = time_dynamic(1);
    printf("%u,%u,%" PRIu64 ",%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n",
           scenario, ROUNDS * KEYS, cold, warm, dynamic, constructed);
}
