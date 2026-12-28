#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void __real_free(void *);

static void *live[4096];
static unsigned attempts, failed, allocated, freed;
static uintptr_t failed_call;

static int reject(void) {
    const char *at = getenv("PYR_FAIL_AT");
    ++attempts;
    if (at && attempts == strtoul(at, NULL, 10)) {
        ++failed;
        return 1;
    }
    return 0;
}

static unsigned lookup(void *pointer) {
    for (unsigned i = 0; i < 4096; ++i) {
        if (live[i] == pointer) return i;
    }
    abort();
}

static void *track(void *pointer) {
    if (pointer) {
        live[lookup(NULL)] = pointer;
        ++allocated;
    }
    return pointer;
}

void *__wrap_malloc(size_t size) {
    if (reject()) {
        failed_call = (uintptr_t)__builtin_extract_return_addr(__builtin_return_address(0)) - 1;
        return NULL;
    }
    return track(__real_malloc(size));
}

void *__wrap_calloc(size_t count, size_t size) {
    return reject() ? NULL : track(__real_calloc(count, size));
}

void *__wrap_realloc(void *pointer, size_t size) {
    if (reject()) return NULL;
    if (!pointer) return track(__real_realloc(NULL, size));
    unsigned index = lookup(pointer);
    assert(size);
    void *next = __real_realloc(pointer, size);
    if (next) live[index] = next;
    return next;
}

void __wrap_free(void *pointer) {
    if (!pointer) return;
    live[lookup(pointer)] = NULL;
    ++freed;
    __real_free(pointer);
}

__attribute__((destructor))
static void report(void) {
    assert(allocated == freed);
    if (failed_call && getenv("PYR_FIELD_FAIL_SITE"))
        fprintf(stderr, "allocation site %lx\n", (unsigned long)failed_call);
    fprintf(stderr, "probe {\"attempts\":%u,\"failed\":%u,\"allocations\":%u,\"frees\":%u}\n",
            attempts, failed, allocated, freed);
}
