#include "list_support.h"
#include "dict_support.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

int __real_pyr_native_list_new(PyrList **, uint64_t, uint64_t, uint64_t);
void __real_pyr_native_list_retain(PyrList *);
void __real_pyr_native_list_release(PyrList *);
int __real_pyr_native_dict_new(PyrDict **, uint64_t, uint64_t);
void __real_pyr_native_dict_retain(PyrDict *);
void __real_pyr_native_dict_release(PyrDict *);
void *__real_memcpy(void *, const void *, size_t);

static unsigned created, retains, releases, element_checks;
static size_t copied;

static const uint64_t *element_counter(const PyrList *list) {
    if (!list || !list->len || !getenv("PYR_TRACE_RECORD_LIST")) return NULL;
    assert(list->len == 1);
    const uint64_t *record = *(const uint64_t *const *)list->data;
    return record - 1;
}

int __wrap_pyr_native_list_new(PyrList **out, uint64_t n, uint64_t stride, uint64_t shared) {
    int status = __real_pyr_native_list_new(out, n, stride, shared);
    assert(shared);
    if (!status) ++created;
    return status;
}

void __wrap_pyr_native_list_retain(PyrList *list) {
    const uint64_t *count = element_counter(list);
    uint64_t previous = count ? *count : 0;
    if (list) ++retains;
    __real_pyr_native_list_retain(list);
    if (count) {
        assert(*count == previous);
        ++element_checks;
    }
}

void __wrap_pyr_native_list_release(PyrList *list) {
    const uint64_t *count = list && !pyr_native_list_last_owner(list) ? element_counter(list) : NULL;
    uint64_t previous = count ? *count : 0;
    if (list) ++releases;
    __real_pyr_native_list_release(list);
    if (count) {
        assert(*count == previous);
        ++element_checks;
    }
}

int __wrap_pyr_native_dict_new(PyrDict **out, uint64_t n, uint64_t shared) {
    int status = __real_pyr_native_dict_new(out, n, shared);
    assert(shared);
    if (!status) ++created;
    return status;
}

void __wrap_pyr_native_dict_retain(PyrDict *dict) {
    if (dict) ++retains;
    __real_pyr_native_dict_retain(dict);
}

void __wrap_pyr_native_dict_release(PyrDict *dict) {
    if (dict) ++releases;
    __real_pyr_native_dict_release(dict);
}

void *__wrap_memcpy(void *dest, const void *source, size_t bytes) {
    copied += bytes;
    return __real_memcpy(dest, source, bytes);
}

__attribute__((destructor))
static void report(void) {
    assert(created + retains == releases);
    fprintf(stderr, "descriptor {\"created\":%u,\"retains\":%u,\"releases\":%u,"
            "\"element_count_unchanged\":%u,\"memcpy_bytes\":%zu}\n",
            created, retains, releases, element_checks, copied);
}
