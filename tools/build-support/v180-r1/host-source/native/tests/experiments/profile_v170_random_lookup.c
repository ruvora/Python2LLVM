/* Synthetic stage measurements using the existing V170 hash and storage. */
#include "../../src/backend/strdict_support.c"
#include "v170_lookup_variants.inc"
#include <assert.h>
#include <inttypes.h>
#include <time.h>

enum { KEYS = 1024 };

typedef struct {
    const unsigned char *data;
    void *owner;
    uint64_t shape;
} PackedSlot;

typedef struct {
    PackedSlot slots[KEYS];
    uint64_t codes[KEYS];
    int64_t values[KEYS];
    unsigned char bytes[KEYS][6];
    PyrStringDict *dict;
    size_t length;
} Fixture;

static uint64_t now(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static void setup(Fixture *f) {
    static const char alphabet[] = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_+";
    assert(pyr_native_strdict_new(&f->dict, 0, 0) == 0);
    f->length = KEYS;
    for (size_t i = 0; i < KEYS; ++i) {
        unsigned char *bytes = f->bytes[i];
        bytes[0] = 0xc3;
        bytes[1] = 0xa9;
        for (size_t j = 0; j < 4; ++j) bytes[j + 2] = (unsigned char)alphabet[(i >> (6 * j)) & 63];
        f->slots[i] = (PackedSlot){bytes, NULL, UTF8 | (UINT64_C(5) << 5) | (UINT64_C(6) << 34)};
        PyrKeyView view = {bytes, 5, UTF8, 6, NULL};
        f->values[i] = (int64_t)(i % 31);
        assert(pyr_native_strdict_set(f->dict, &view, &f->values[i], 1, NULL, PYR_RECORD_BORROWED, NULL) == 0);
        f->codes[i] = hash(direct(&view));
    }
}

static inline uint64_t next(uint64_t state) { return (state * 48271) % UINT64_C(2147483647); }

/* The checksum changes with the selected rows in every measurement. */
#define STAGE(name, expression) \
__attribute__((noinline, noclone)) static uint64_t name(const Fixture *f, uint64_t n) { \
    uint64_t state = 17, total = 0; \
    for (uint64_t i = 0; i < n; ++i) { \
        state = next(state); \
        size_t slot = state % KEYS; \
        if (slot >= f->length) abort(); \
        PackedSlot view = f->slots[slot]; \
        const uint64_t points = (view.shape >> 5) & ((UINT64_C(1) << 29) - 1); \
        const uint64_t kind = view.shape & 31; \
        const uint64_t aux = view.shape >> 34; \
        const DirectKey key = lookup_direct_parts(view.data, points, kind, aux); \
        (void)key; \
        total += (uint64_t)(expression); \
    } \
    return total; \
}

STAGE(slot_view, key.count + key.width + key.data[2])
STAGE(hash_only, hash(key))
STAGE(prehashed, search(f->dict, key, f->codes[slot]).row)
STAGE(internal, search(f->dict, key, hash(key)).row)
STAGE(public_abi, pyr_native_strdict_find_parts(f->dict, view.data, points, kind, aux))
STAGE(row_only, lookup_row_only(f->dict, key, hash(key)))
STAGE(short_first, lookup_short_first(f->dict, key, hash(key)))

int main(void) {
    static const struct {
        const char *name;
        uint64_t (*run)(const Fixture *, uint64_t);
    } phases[] = {{"slot_view", slot_view}, {"hash_only", hash_only}, {"prehashed", prehashed},
                  {"internal", internal}, {"public_abi", public_abi}, {"row_only", row_only},
                  {"short_first", short_first}};
    const size_t count = sizeof phases / sizeof *phases;
    Fixture f;
    setup(&f);
    const uint64_t n = 3000000;
    for (size_t pair = 0; pair < 9; ++pair) {
        uint64_t expected = 0;
        for (size_t turn = 0; turn < count; ++turn) {
            size_t phase = (pair + (pair % 2 ? count - 1 - turn : turn)) % count;
            uint64_t before = now();
            uint64_t observed = phases[phase].run(&f, n);
            uint64_t elapsed = now() - before;
            if (phase >= 2) {
                if (expected) assert(observed == expected);
                expected = observed;
            }
            printf("%zu %s %" PRIu64 " %" PRIu64 "\n", pair, phases[phase].name, elapsed, observed);
        }
    }
    pyr_native_strdict_drop(f.dict, PYR_RECORD_BORROWED);
}
