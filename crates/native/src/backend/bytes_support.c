#include "bytes_support.h"
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

_Static_assert(sizeof(PyrBytes) == 24 && _Alignof(PyrBytes) == 8, "unexpected bytes ABI");
_Static_assert(offsetof(PyrBytes, length) == 8 && offsetof(PyrBytes, allocation) == 16,
               "unexpected bytes offsets");

enum { MEMORY_ERROR = 8, OVERFLOW_ERROR = 9 };
static const unsigned char empty[1];

static void copy_bytes(unsigned char *target, const unsigned char *source, size_t length) {
    if (length > 8) {
        memcpy(target, source, length);
    } else if (length >= 4) {
        memcpy(target, source, 4);
        memcpy(target + length - 4, source + length - 4, 4);
    } else if (length >= 2) {
        memcpy(target, source, 2);
        memcpy(target + length - 2, source + length - 2, 2);
    } else if (length == 1) {
        *target = *source;
    }
}

int pyr_native_bytes_concat(PyrBytes *out, const unsigned char *left, uint64_t left_length,
                            const unsigned char *right, uint64_t right_length) {
    if (left_length > (uint64_t)PTRDIFF_MAX || right_length > (uint64_t)PTRDIFF_MAX - left_length) {
        *out = (PyrBytes){empty, 0, NULL};
        return OVERFLOW_ERROR;
    }
    size_t length = (size_t)(left_length + right_length);
    if (length == 0) {
        *out = (PyrBytes){empty, 0, NULL};
        return 0;
    }
    unsigned char *data = malloc(length);
    if (data == NULL) {
        *out = (PyrBytes){empty, 0, NULL};
        return MEMORY_ERROR;
    }
    copy_bytes(data, left, (size_t)left_length);
    copy_bytes(data + left_length, right, (size_t)right_length);
    *out = (PyrBytes){data, length, data};
    return 0;
}

int pyr_native_bytes_base64(PyrBytes *out, const unsigned char *input, uint64_t length) {
    static const unsigned char alphabet[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    *out = (PyrBytes){empty, 0, NULL};
    uint64_t groups = length / 3 + (length % 3 != 0);
    if (groups > (uint64_t)PTRDIFF_MAX / 4) {
        return OVERFLOW_ERROR;
    }
    if (groups == 0) {
        return 0;
    }
    size_t size = (size_t)groups * 4;
    unsigned char *data = malloc(size);
    if (data == NULL) {
        return MEMORY_ERROR;
    }
    unsigned char *output = data;
    for (; length >= 3; length -= 3, input += 3, output += 4) {
        output[0] = alphabet[input[0] >> 2];
        output[1] = alphabet[((input[0] & 3) << 4) | (input[1] >> 4)];
        output[2] = alphabet[((input[1] & 15) << 2) | (input[2] >> 6)];
        output[3] = alphabet[input[2] & 63];
    }
    if (length != 0) {
        unsigned int second = length == 2 ? input[1] : 0;
        output[0] = alphabet[input[0] >> 2];
        output[1] = alphabet[((input[0] & 3) << 4) | (second >> 4)];
        output[2] = length == 2 ? alphabet[(second & 15) << 2] : '=';
        output[3] = '=';
    }
    *out = (PyrBytes){data, size, data};
    return 0;
}
