/* Link with GNU --wrap to measure list-owned allocations outside timed runs. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef PYR_TRACE_USABLE_BYTES
#include <malloc.h>
#endif

void *__real_malloc(size_t);
void *__real_realloc(void *, size_t);
void __real_free(void *);

typedef struct {
    uintptr_t pointer;
    size_t bytes;
#ifdef PYR_TRACE_USABLE_BYTES
    size_t usable;
#endif
} Allocation;
static Allocation active[1024];
static size_t mallocs, reallocs, frees, moves, inplace, failures;
static size_t live, peak_live, live_bytes, peak_bytes, moved_requested_bytes;
static size_t largest_final_free_bytes;
#ifdef PYR_TRACE_USABLE_BYTES
static size_t live_usable_bytes, peak_usable_bytes;
#endif
#ifdef PYR_TRACE_REF_ELEMENTS
static size_t element_copied_bytes, string_body_written, element_retains, element_releases;
static size_t static_borrows, element_moves, element_pops;
static size_t inline_retains, inline_moves, inline_pops, generated_releases, inline_slot_bytes;

void pyr_test_copy_bytes(size_t read, size_t written) {
    (void)read;
    string_body_written += written;
}
void pyr_test_ref_copy(size_t bytes) { element_copied_bytes += bytes; }
void pyr_test_ref_retain(size_t count) { element_retains += count; }
void pyr_test_ref_release(size_t count) { element_releases += count; }
void pyr_test_ref_static_borrow(size_t count) { static_borrows += count; }
void pyr_test_ref_move(size_t count) { element_moves += count; }
void pyr_test_ref_pop(size_t count) { element_pops += count; }
void pyr_test_ref_inline_retain(size_t count) { inline_retains += count; }
void pyr_test_ref_inline_move(size_t count) { inline_moves += count; }
void pyr_test_ref_inline_pop(size_t count) { inline_pops += count; }
void pyr_test_ref_generated_release(void *owner) { generated_releases += ((uintptr_t)owner & 1) != 0; }
void pyr_test_ref_inline_slot_bytes(size_t count) { inline_slot_bytes += count; }
#endif
#ifdef PYR_TRACE_LIST_RC
static size_t retains, releases;
void __real_pyr_native_list_retain(void *pointer);
void __real_pyr_native_list_release(void *pointer);

void __wrap_pyr_native_list_retain(void *pointer) {
    retains += pointer != NULL;
    __real_pyr_native_list_retain(pointer);
}

void __wrap_pyr_native_list_release(void *pointer) {
    releases += pointer != NULL;
    __real_pyr_native_list_release(pointer);
}
#endif

static size_t remove_allocation(uintptr_t key) {
    if (key == 0) {
        return 0;
    }
    for (size_t index = 0; index < live; ++index) {
        if (active[index].pointer == key) {
            size_t bytes = active[index].bytes;
#ifdef PYR_TRACE_USABLE_BYTES
            live_usable_bytes -= active[index].usable;
#endif
            active[index] = active[--live];
            live_bytes -= bytes;
            return bytes;
        }
    }
    abort();
}

static void add_allocation(void *address, size_t bytes) {
    if (address) {
        if (live == sizeof(active) / sizeof(active[0])) {
            abort();
        }
        active[live] = (Allocation){.pointer = (uintptr_t)address, .bytes = bytes};
#ifdef PYR_TRACE_USABLE_BYTES
        active[live].usable = malloc_usable_size(address);
        live_usable_bytes += active[live].usable;
        if (peak_usable_bytes < live_usable_bytes) {
            peak_usable_bytes = live_usable_bytes;
        }
#endif
        ++live;
        if (peak_live < live) {
            peak_live = live;
        }
        live_bytes += bytes;
        if (peak_bytes < live_bytes) {
            peak_bytes = live_bytes;
        }
    } else {
        ++failures;
    }
}

void *__wrap_malloc(size_t bytes) {
    ++mallocs;
    void *pointer = __real_malloc(bytes);
    add_allocation(pointer, bytes);
    return pointer;
}

#ifdef PYR_TRACE_DICT_STORAGE
void *__real_calloc(size_t, size_t);
static size_t callocs;

void *__wrap_calloc(size_t count, size_t size) {
    ++callocs;
    void *pointer = __real_calloc(count, size);
    add_allocation(pointer, pointer ? count * size : 0);
    return pointer;
}
#endif

void *__wrap_realloc(void *old, size_t bytes) {
    ++reallocs;
    uintptr_t key = (uintptr_t)old;
    void *pointer = __real_realloc(old, bytes);
    if (!pointer) {
        ++failures;
        return NULL;
    }
    size_t previous = remove_allocation(key);
    if (key) {
        if (key == (uintptr_t)pointer) {
            ++inplace;
        } else {
            ++moves;
            moved_requested_bytes += previous;
        }
    }
    add_allocation(pointer, bytes);
    return pointer;
}

void __wrap_free(void *pointer) {
    if (pointer) {
        ++frees;
    }
    size_t bytes = remove_allocation((uintptr_t)pointer);
    if (largest_final_free_bytes < bytes) {
        largest_final_free_bytes = bytes;
    }
    __real_free(pointer);
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"malloc\":%zu,\"realloc\":%zu,\"free\":%zu,\"moved\":%zu,"
        "\"inplace\":%zu,\"failed\":%zu,\"peak_allocations\":%zu,\"peak_requested_bytes\":%zu,"
        "\"moved_requested_bytes\":%zu,\"largest_final_free_bytes\":%zu,\"live_at_exit\":%zu",
        mallocs, reallocs, frees, moves, inplace, failures, peak_live, peak_bytes,
        moved_requested_bytes, largest_final_free_bytes, live);
#ifdef PYR_TRACE_USABLE_BYTES
    fprintf(stderr, ",\"peak_allocator_usable_bytes\":%zu", peak_usable_bytes);
#endif
#ifdef PYR_TRACE_LIST_RC
    fprintf(stderr, ",\"retains\":%zu,\"releases\":%zu", retains, releases);
#endif
#ifdef PYR_TRACE_DICT_STORAGE
    fprintf(stderr, ",\"calloc\":%zu", callocs);
#endif
#ifdef PYR_TRACE_REF_ELEMENTS
    fprintf(stderr, ",\"element_copied_bytes\":%zu,\"string_body_written_by_c\":%zu,"
        "\"element_retains\":%zu,\"element_releases\":%zu,\"static_borrows\":%zu,"
        "\"element_moves\":%zu,\"element_pops\":%zu",
        element_copied_bytes, string_body_written, element_retains, element_releases,
        static_borrows, element_moves, element_pops);
    fprintf(stderr, ",\"inline_retains\":%zu,\"inline_moves\":%zu,\"inline_pops\":%zu,"
                    "\"generated_shared_releases\":%zu,\"inline_slot_move_bytes\":%zu",
        inline_retains, inline_moves, inline_pops, generated_releases, inline_slot_bytes);
#endif
    fputs("}\n", stderr);
}
