/* Debian/glibc probe. The count runs are separate from the timing runs. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern void *__libc_malloc(size_t size);
extern void *__libc_calloc(size_t count, size_t size);
extern void *__libc_realloc(void *pointer, size_t size);

static _Atomic size_t allocations, reallocations, allocated_bytes, copy_calls, copy_bytes;
static void *(*next_memcpy)(void *, const void *, size_t);
static void *(*next_memmove)(void *, const void *, size_t);

static void count(_Atomic size_t *counter, size_t amount) {
    atomic_fetch_add_explicit(counter, amount, memory_order_relaxed);
}

__attribute__((constructor)) static void resolve(void) {
    next_memcpy = dlsym(RTLD_NEXT, "memcpy");
    next_memmove = dlsym(RTLD_NEXT, "memmove");
    if (!next_memcpy || !next_memmove) abort();
}

void *malloc(size_t size) {
    void *pointer = __libc_malloc(size);
    if (pointer) {
        count(&allocations, 1);
        count(&allocated_bytes, size);
    }
    return pointer;
}

void *calloc(size_t items, size_t size) {
    void *pointer = __libc_calloc(items, size);
    if (pointer) {
        count(&allocations, 1);
        count(&allocated_bytes, items * size);
    }
    return pointer;
}

void *realloc(void *previous, size_t size) {
    const int has_owner = previous != NULL;
    void *pointer = __libc_realloc(previous, size);
    if (pointer) {
        count(has_owner ? &reallocations : &allocations, 1);
        count(&allocated_bytes, size);
    }
    return pointer;
}

static void *early_move(void *destination, const void *source, size_t size) {
    unsigned char *to = destination;
    const unsigned char *from = source;
    if ((uintptr_t)to <= (uintptr_t)from) {
        for (size_t index = 0; index < size; ++index) to[index] = from[index];
    } else {
        for (size_t index = size; index != 0; --index) to[index - 1] = from[index - 1];
    }
    return destination;
}

void *memcpy(void *destination, const void *source, size_t size) {
    if (!next_memcpy) return early_move(destination, source, size);
    count(&copy_calls, 1);
    count(&copy_bytes, size);
    return next_memcpy(destination, source, size);
}

void *memmove(void *destination, const void *source, size_t size) {
    if (!next_memmove) return early_move(destination, source, size);
    count(&copy_calls, 1);
    count(&copy_bytes, size);
    return next_memmove(destination, source, size);
}

__attribute__((destructor)) static void report(void) {
    dprintf(2, "p2l-counts %zu %zu %zu %zu %zu\n",
        atomic_load(&allocations), atomic_load(&reallocations),
        atomic_load(&allocated_bytes), atomic_load(&copy_calls), atomic_load(&copy_bytes));
}
