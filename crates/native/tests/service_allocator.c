/* Link only into the service proof module. Wrap its allocations without
 * replacing the compiler process or the Rust binder's allocator. */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void __real_free(void *);

static void *owners[4096];
static uint64_t attempts, remaining, faults, fail_at;

void pyr_probe_reset(uint64_t fail) {
    if (remaining) {
        abort();
    }
    attempts = faults = 0;
    fail_at = fail;
}

uint64_t pyr_probe_attempts(void) { return attempts; }
uint64_t pyr_probe_live(void) { return remaining; }
uint64_t pyr_probe_faults(void) { return faults; }

static size_t owner_index(void *pointer) {
    for (size_t i = 0; i < 4096; ++i) {
        if (owners[i] == pointer) {
            return i;
        }
    }
    return 4096;
}

static void *record(void *pointer) {
    if (pointer) {
        size_t index = owner_index(NULL);
        if (index == 4096 || owner_index(pointer) != 4096) {
            abort();
        }
        owners[index] = pointer;
        ++remaining;
    }
    return pointer;
}

void *__wrap_malloc(size_t bytes) {
    return ++attempts == fail_at ? NULL : record(__real_malloc(bytes));
}

void *__wrap_calloc(size_t count, size_t bytes) {
    return ++attempts == fail_at ? NULL : record(__real_calloc(count, bytes));
}

void __wrap_free(void *pointer) {
    if (pointer) {
        size_t index = owner_index(pointer);
        if (index == 4096) {
            ++faults;
            return;
        }
        owners[index] = NULL;
        --remaining;
        __real_free(pointer);
    }
}

void *__wrap_realloc(void *pointer, size_t bytes) {
    if (!pointer) {
        return __wrap_malloc(bytes);
    }
    if (bytes == 0) {
        __wrap_free(pointer);
        return NULL;
    }
    size_t index = owner_index(pointer);
    if (index == 4096) {
        ++faults;
        return NULL;
    }
    if (++attempts == fail_at) {
        return NULL;
    }
    void *new_pointer = __real_realloc(pointer, bytes);
    if (new_pointer) {
        owners[index] = new_pointer;
    }
    return new_pointer;
}
