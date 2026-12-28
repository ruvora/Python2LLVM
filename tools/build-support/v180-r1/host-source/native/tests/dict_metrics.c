/* Per-process evidence from relinking the application's unmodified generated object. */
#include "../src/backend/dict_support.h"
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { void *address; size_t bytes; } Allocation;
static Allocation allocations[256];
static uint64_t current, peak, allocated, freed, requests, probes, steps, longest;
static uint64_t rehashes, compactions, moved, retains, releases, tombstones;

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void __real_free(void *);
void __real_pyr_native_dict_retain(PyrDict *);
void __real_pyr_native_dict_release(PyrDict *);
int __real_pyr_native_dict_delete(PyrDict *, int64_t);

static void *count(void *p, size_t bytes) {
    if (!p) return p;
    size_t i = 0;
    while (i < 256 && allocations[i].address) ++i;
    if (i == 256) abort();
    allocations[i] = (Allocation){p, bytes};
    current += bytes;
    requests += bytes;
    ++allocated;
    if (peak < current) peak = current;
    return p;
}

void *__wrap_malloc(size_t bytes) { return count(__real_malloc(bytes), bytes); }
void *__wrap_calloc(size_t n, size_t bytes) { return count(__real_calloc(n, bytes), n * bytes); }
void __wrap_free(void *p) {
    if (p) {
        size_t i = 0;
        while (i < 256 && allocations[i].address != p) ++i;
        if (i == 256) abort();
        current -= allocations[i].bytes;
        allocations[i] = (Allocation){0};
        ++freed;
    }
    __real_free(p);
}

void pyr_dict_probe_steps(uint64_t count) {
    ++probes;
    steps += count;
    if (count > longest) longest = count;
}

void pyr_dict_storage_change(int rehashed, int compacted, uint64_t bytes) {
    rehashes += rehashed;
    compactions += compacted;
    moved += bytes;
}

void __wrap_pyr_native_dict_retain(PyrDict *d) {
    retains += d != NULL;
    __real_pyr_native_dict_retain(d);
}

void __wrap_pyr_native_dict_release(PyrDict *d) {
    releases += d != NULL;
    __real_pyr_native_dict_release(d);
}

int __wrap_pyr_native_dict_delete(PyrDict *d, int64_t key) {
    int status = __real_pyr_native_dict_delete(d, key);
    if (status == 0) {
        uint64_t dead_buckets = d->bucket_used - d->len;
        if (dead_buckets > tombstones) tombstones = dead_buckets;
    }
    return status;
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"allocations\":%" PRIu64 ",\"frees\":%" PRIu64
        ",\"request_bytes\":%" PRIu64 ",\"peak_live_bytes\":%" PRIu64
        ",\"leaked_bytes\":%" PRIu64 ",\"rehashes\":%" PRIu64
        ",\"compactions\":%" PRIu64 ",\"moved_bytes\":%" PRIu64
        ",\"probe_calls_including_rehash\":%" PRIu64 ",\"probe_steps\":%" PRIu64
        ",\"max_probe_steps\":%" PRIu64 ",\"max_tombstones\":%" PRIu64
        ",\"retains\":%" PRIu64 ",\"releases\":%" PRIu64 "}\n",
        allocated, freed, requests, peak, current, rehashes, compactions, moved,
        probes, steps, longest, tombstones, retains, releases);
}
