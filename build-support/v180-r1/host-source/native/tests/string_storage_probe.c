#include <assert.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct {
    const unsigned char *data;
    uint64_t length;
    uint64_t kind;
    uint64_t auxiliary;
    void *allocation;
} NativeString;

int pyr_native_string_concat(NativeString *, const unsigned char *, uint64_t, uint64_t, uint64_t,
                             const unsigned char *, uint64_t, uint64_t, uint64_t, unsigned);
int pyr_native_string_copy(NativeString *, const unsigned char *, uint64_t, uint64_t, uint64_t);
void pyr_native_string_window(NativeString *, const unsigned char *, uint64_t, uint64_t, uint64_t,
                              uint64_t, uint64_t);

int main(void) {
    static const unsigned char letter = 'a';
    NativeString result;
    assert(pyr_native_string_concat(&result, &letter, INT64_MAX, 9, INT64_MAX, &letter, 1, 9, 1, 0) == 9);
    assert(result.length == 0 && !result.allocation);
    assert(pyr_native_string_copy(&result, &letter, PTRDIFF_MAX / 4 + 1, 4, 0) == 8);
    assert(result.length == 0 && !result.allocation);
    assert(pyr_native_string_concat(&result, &letter, 0, 9, 0, &letter, 0, 9, 0, 0) == 0);
    assert(result.length == 0 && !result.allocation);
    assert(pyr_native_string_concat(&result, &letter, 1, 9, 1, &letter, 1, 9, 1, 0) == 0);
    assert(result.length == 2 && result.data[0] == 'a' && result.data[1] == 'a');
    free(result.allocation);
    static const unsigned char prefix[129] = { 'a' };
    static const unsigned char emoji[] = "\xf0\x9f\x99\x82";
    assert(pyr_native_string_concat(&result, prefix, 129, 9, 129, emoji, 1, 16, 4, 2) == 0);
    assert(result.length == 130 && result.kind == 17 && result.allocation);
    NativeString view, tail, copy;
    pyr_native_string_window(&view, result.data, result.length, result.kind, result.auxiliary, 63, 67);
    pyr_native_string_window(&tail, view.data, view.length, view.kind, view.auxiliary, 66, 1);
    assert(tail.auxiliary == 129 && tail.length == 1 && !tail.allocation);
    assert(pyr_native_string_copy(&copy, tail.data, tail.length, tail.kind, tail.auxiliary) == 0);
    free(result.allocation);
    assert(copy.data[0] == 0xf0 && copy.data[3] == 0x82 && copy.auxiliary == 4);
    free(copy.allocation);
}
