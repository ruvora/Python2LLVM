/* Counts actual allocator operations and validates each generated RC update. */
#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

void *__real_malloc(size_t size);
void __real_free(void *pointer);

static uint64_t *live[64];
static uint64_t *cleanup_stack[64];
static unsigned free_order[64];
static unsigned attempts, allocated, freed, retained, released, failed;
static unsigned depth, peak_depth;
static uint64_t peak;

void *__wrap_malloc(size_t size) {
    const char *fault = getenv("PYR_FIELD_FAIL_AT");
    if (++attempts == (fault ? strtoul(fault, NULL, 10) : 0)) {
        ++failed;
        return NULL;
    }
    uint64_t *pointer = __real_malloc(size);
    assert(pointer && allocated < sizeof(live) / sizeof(live[0]));
    live[allocated++] = pointer;
    return pointer;
}

void __wrap_free(void *pointer) {
    for (unsigned i = 0; i < allocated; ++i) {
        if (live[i] == pointer) {
            assert(pointer && *live[i] == 0);
            assert(depth && cleanup_stack[depth - 1] == pointer);
            cleanup_stack[depth - 1] = NULL;
            live[i] = NULL;
            free_order[freed++] = i + 1;
            __real_free(pointer);
            return;
        }
    }
    abort();
}

void pyr_test_record_field_cleanup_enter(uint64_t *header) {
    assert(*header == 0 && depth < sizeof(cleanup_stack) / sizeof(cleanup_stack[0]));
    cleanup_stack[depth++] = header;
    if (depth > peak_depth) peak_depth = depth;
}

void pyr_test_record_field_cleanup_leave(void) {
    assert(depth && cleanup_stack[depth - 1] == NULL);
    --depth;
}

void pyr_test_record_field_rc(unsigned increment, uint64_t *header, uint64_t next) {
    unsigned i = 0;
    while (i < allocated && live[i] != header) ++i;
    assert(i < allocated && *header > 0);
    if (increment) {
        assert(*header < UINT64_MAX && next == *header + 1);
        ++retained;
    } else {
        assert(next == *header - 1);
        ++released;
    }
    if (next > peak) peak = next;
}

__attribute__((destructor))
static void report(void) {
    assert(depth == 0 && allocated == freed && released == allocated + retained);
    fprintf(stderr, "probe {\"attempts\":%u,\"allocations\":%u,\"frees\":%u,"
            "\"retains\":%u,\"releases\":%u,\"failed\":%u,\"peak_rc\":%" PRIu64 ","
            "\"peak_cleanup_depth\":%u,\"free_order\":[",
            attempts, allocated, freed, retained, released, failed, peak, peak_depth);
    for (unsigned i = 0; i < freed; ++i) fprintf(stderr, "%s%u", i ? "," : "", free_order[i]);
    fputs("]}\n", stderr);
}
