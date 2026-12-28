#include "bytes_support.h"
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>

static int fail_next;
void *__real_malloc(size_t length);
void *__wrap_malloc(size_t length) {
    if (fail_next) {
        fail_next = 0;
        return NULL;
    }
    return __real_malloc(length);
}

int main(void) {
    unsigned successful = 0, failures = 0;
    for (size_t left_size = 0; left_size <= 20; ++left_size) {
        for (size_t right_size = 0; right_size <= 20; ++right_size) {
            unsigned char *left = left_size ? malloc(left_size) : NULL;
            unsigned char *right = right_size ? malloc(right_size) : NULL;
            assert((left || left_size == 0) && (right || right_size == 0));
            for (size_t i = 0; i < left_size; ++i) left[i] = (unsigned char)(255 - i);
            for (size_t i = 0; i < right_size; ++i) right[i] = (unsigned char)i;
            PyrBytes out;
            assert(pyr_native_bytes_concat(&out, left, left_size, right, right_size) == 0);
            assert(out.length == left_size + right_size);
            assert((out.length == 0) == (out.allocation == NULL));
            for (size_t i = 0; i < left_size; ++i) assert(out.data[i] == left[i]);
            for (size_t i = 0; i < right_size; ++i) assert(out.data[left_size + i] == right[i]);
            free(out.allocation);
            ++successful;
            if (left_size || right_size) {
                fail_next = 1;
                assert(pyr_native_bytes_concat(&out, left, left_size, right, right_size) == 8);
                assert(fail_next == 0 && out.length == 0 && out.allocation == NULL);
                ++failures;
            }
            free(right);
            free(left);
        }
    }
    PyrBytes out;
    assert(pyr_native_bytes_concat(&out, NULL, UINT64_MAX, NULL, 1) == 9);
    assert(out.allocation == NULL && out.length == 0);
    printf("success=%u injected_oom=%u overflow=1\n", successful, failures);
}
