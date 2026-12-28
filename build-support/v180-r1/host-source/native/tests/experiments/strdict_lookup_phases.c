/* CPU phase measurements. Compile separately from the application runtime. */
#include "../../src/backend/strdict_support.c"
#include <assert.h>
#include <inttypes.h>
#include <time.h>

enum { KEYS = 64, MAX_LEN = 1920, LOOKUPS = 64000, TRIALS = 7, PHASES = 7 };
static unsigned char body[MAX_LEN + KEYS];
static unsigned char other[MAX_LEN * KEYS];
static PyrKeyView views[KEYS];
static DirectKey keys[KEYS], copies[KEYS], latin[KEYS];
static uint64_t codes[KEYS];

static uint64_t cpu_ns(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static void run(unsigned length, unsigned trial) {
    seed[0] = UINT64_C(0x74b2a0c3d3a8110d) + trial;
    seed[1] = UINT64_C(0x2a55833528fe1cd7) - trial;
    seeded = 1;
    memset(static_hashes, 0, sizeof(static_hashes));
    PyrStringDict *dict;
    assert(!pyr_native_strdict_new(&dict, KEYS, 0));
    for (unsigned i = 0; i < sizeof(body); ++i) body[i] = (unsigned char)(' ' + i % 81);
    for (unsigned i = 0; i < KEYS; ++i) {
        memcpy(other + i * MAX_LEN, body + i, length);
        views[i] = (PyrKeyView){body + i, length, ASCII, length, NULL};
        keys[i] = direct(&views[i]);
        copies[i] = (DirectKey){other + i * MAX_LEN, length, 0};
        latin[i] = (DirectKey){other + i * MAX_LEN, length, 1};
        codes[i] = hash(keys[i]);
        assert(!pyr_native_strdict_set(dict, &views[i], i, PYR_STRDICT_PROGRAM_STATIC, NULL));
        assert(dict->len == i + 1 && equal(keys[i], copies[i]) && equal(keys[i], latin[i]));
    }

    uint64_t time[PHASES], output[PHASES] = {0};
    for (unsigned round = 0; round < PHASES; ++round) {
        unsigned phase = (round + trial) % PHASES;
        uint64_t sum = 0;
        uint64_t start = cpu_ns();
        for (unsigned i = 0; i < LOOKUPS; ++i) {
            unsigned k = (i * 37u + i / KEYS) % KEYS;
            switch (phase) {
            case 0: sum += hash(keys[k]); break;
            case 1: sum += search(dict, keys[k], codes[k]).row; break;
            case 2: sum += equal(keys[k], copies[k]); break;
            case 3: sum += equal(keys[k], latin[k]); break;
            case 4: sum += pyr_native_strdict_find(dict, &views[k]); break;
            case 5: sum += equal(keys[k], keys[k]); break;
            case 6: sum += pyr_native_strdict_find_static_parts(dict, views[k].data,
                        length, ASCII, length); break;
            }
        }
        time[phase] = cpu_ns() - start;
        output[phase] = sum;
    }
    assert(output[1] == output[4] && output[4] == output[6]);
    assert(output[2] == LOOKUPS && output[3] == LOOKUPS && output[5] == LOOKUPS);
    printf("%u,%u", length, trial);
    for (unsigned i = 0; i < PHASES; ++i) printf(",%" PRIu64, time[i]);
    printf(",%" PRIu64 "\n", output[0]);
    pyr_native_strdict_drop(dict);
}

int main(void) {
    static const unsigned char ambiguous[] = {0xc3, 0xa9};
    assert(!equal((DirectKey){ambiguous, 2, 0}, (DirectKey){ambiguous, 2, 1}));
    puts("bytes,seed,hash_ns,prehashed_hit_ns,equal_utf8_ns,equal_cross_ns,full_ns,equal_same_range_ns,memo_hit_ns,checksum");
    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        run(4, trial);
        run(192, trial);
        run(1920, trial);
    }
}
