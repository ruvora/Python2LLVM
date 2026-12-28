/* Measure representation costs with the product hash and prebuilt equivalent keys. */
#include "../../src/backend/strdict_support.c"
#include <assert.h>
#include <inttypes.h>
#include <time.h>

enum { KEY_COUNT = 256, POINTS = 64, HASH_COUNT = 200000 };
static unsigned char fixed[KEY_COUNT][POINTS * 4], utf8[KEY_COUNT][POINTS * 4];
static DirectKey keys[2][KEY_COUNT];

static uint64_t cpu_ns(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &time) == 0);
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

static void prepare(unsigned width, unsigned first, unsigned span) {
    for (unsigned key = 0; key < KEY_COUNT; ++key) {
        size_t bytes = 0;
        for (unsigned index = 0; index < POINTS; ++index) {
            uint32_t cp = first + ((key * 17 + index * (key | 1)) % span);
            for (unsigned i = 0; i < width; ++i) {
                fixed[key][index * width + i] = (unsigned char)(cp >> (8 * i));
            }
            bytes += encode(cp, utf8[key] + bytes);
        }
        keys[0][key] = (DirectKey){fixed[key], POINTS, width};
        keys[1][key] = (DirectKey){utf8[key], bytes, 0};
        assert(equal(keys[0][key], keys[1][key]));
        assert(hash(keys[0][key]) == hash(keys[1][key]));
    }
}

static uint64_t measure(const DirectKey *data, uint64_t *result) {
    uint64_t sum = 0;
    uint64_t start = cpu_ns();
    for (unsigned i = 0; i < HASH_COUNT; ++i) {
        sum += hash(data[(i * 131u) % KEY_COUNT]);
    }
    uint64_t elapsed = cpu_ns() - start;
    *result = sum;
    return elapsed;
}

int main(void) {
    const struct { const char *name; unsigned width, first, span; } cases[] = {
        {"ASCII", 1, 32, 94}, {"Latin-1", 1, 160, 96},
        {"BMP", 2, 0xac00, 256}, {"supplementary", 4, 0x1f300, 256}
    };
    puts("case,seed,fixed_cpu_ns,utf8_cpu_ns");
    for (size_t id = 0; id < sizeof(cases) / sizeof(cases[0]); ++id) {
        for (unsigned n = 0; n < 5; ++n) {
            seed[0] = UINT64_C(0xbd861237fd235953) + n;
            seed[1] = UINT64_C(0x8dbfce657b8b79aa) - n;
            prepare(cases[id].width, cases[id].first, cases[id].span);
            uint64_t result[2], times[2];
            times[n % 2] = measure(keys[n % 2], &result[n % 2]);
            times[1 - n % 2] = measure(keys[1 - n % 2], &result[1 - n % 2]);
            assert(result[0] == result[1]);
            printf("%s,%u,%" PRIu64 ",%" PRIu64 "\n", cases[id].name, n, times[0], times[1]);
        }
    }
}
