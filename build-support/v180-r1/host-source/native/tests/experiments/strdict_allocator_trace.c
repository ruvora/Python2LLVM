/* Link V166 code and the support object with --wrap for the functions below. */
#include "../../src/backend/strdict_support.h"

#include <stdio.h>
#include <stdlib.h>

void *__real_malloc(size_t bytes);
void *__real_calloc(size_t count, size_t bytes);
void __real_free(void *pointer);
void *__real_memcpy(void *out, const void *in, size_t bytes);
int __real_pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *key,
                                 uint64_t value, uint64_t is_static, void **owner);
void __real_pyr_native_strdict_retain(PyrStringDict *dict);
void __real_pyr_native_strdict_release(PyrStringDict *dict);
void __real_pyr_native_strdict_drop(PyrStringDict *dict);

static size_t allocations, frees, requested_bytes, copy_bytes, transferred_keys;
static size_t retain_calls, release_calls;
static struct { void *pointer; size_t bytes; } live[65536];
static size_t live_count, live_bytes, peak_count, peak_bytes;
static size_t bytes_before_last_dict_drop;

static void register_allocation(void *pointer, size_t bytes) {
    if (!pointer) return;
    if (live_count == sizeof(live) / sizeof(live[0])) abort();
    live[live_count].pointer = pointer;
    live[live_count++].bytes = bytes;
    ++allocations;
    requested_bytes += bytes;
    live_bytes += bytes;
    if (live_count > peak_count) peak_count = live_count;
    if (live_bytes > peak_bytes) peak_bytes = live_bytes;
}

void *__wrap_malloc(size_t bytes) {
    void *pointer = __real_malloc(bytes);
    register_allocation(pointer, bytes);
    return pointer;
}

void *__wrap_calloc(size_t count, size_t bytes) {
    void *pointer = __real_calloc(count, bytes);
    register_allocation(pointer, count * bytes);
    return pointer;
}

void __wrap_free(void *pointer) {
    if (pointer) {
        size_t index = 0;
        while (index < live_count && live[index].pointer != pointer) ++index;
        if (index == live_count) abort();
        live_bytes -= live[index].bytes;
        live[index] = live[--live_count];
        ++frees;
    }
    __real_free(pointer);
}

void *__wrap_memcpy(void *out, const void *in, size_t bytes) {
    copy_bytes += bytes;
    return __real_memcpy(out, in, bytes);
}

#ifndef PYR_STATIC_ONLY
int __wrap_pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *key,
                                 uint64_t value, uint64_t is_static, void **owner) {
    int eligible = owner && *owner;
    int status = __real_pyr_native_strdict_set(dict, key, value, is_static, owner);
    transferred_keys += !status && eligible && !*owner;
    return status;
}

void __wrap_pyr_native_strdict_retain(PyrStringDict *dict) {
    retain_calls += dict != NULL;
    __real_pyr_native_strdict_retain(dict);
}

void __wrap_pyr_native_strdict_release(PyrStringDict *dict) {
    release_calls += dict != NULL;
    __real_pyr_native_strdict_release(dict);
}

void __wrap_pyr_native_strdict_drop(PyrStringDict *dict) {
    if (dict) bytes_before_last_dict_drop = live_bytes;
    __real_pyr_native_strdict_drop(dict);
}
#endif

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"allocations\":%zu,\"frees\":%zu,\"requested_bytes\":%zu,"
                    "\"linked_memcpy_bytes\":%zu,\"transferred_keys\":%zu,"
                    "\"retains\":%zu,\"releases\":%zu,\"peak_live_allocations\":%zu,"
                    "\"peak_live_requested_bytes\":%zu,\"bytes_before_last_dict_drop\":%zu,"
                    "\"live_at_exit\":%zu}\n",
            allocations, frees, requested_bytes, copy_bytes, transferred_keys, retain_calls, release_calls,
            peak_count, peak_bytes, bytes_before_last_dict_drop, live_count);
}
