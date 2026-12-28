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
