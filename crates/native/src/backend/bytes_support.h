#ifndef PYR_NATIVE_BYTES_SUPPORT_H
#define PYR_NATIVE_BYTES_SUPPORT_H

#include <stdint.h>

typedef struct {
    const unsigned char *data;
    uint64_t length;
    void *allocation;
} PyrBytes;

/* Out is a fresh, unpublished result. A non-null allocation is freed once by its owner. */
int pyr_native_bytes_concat(PyrBytes *out, const unsigned char *left, uint64_t left_length,
                            const unsigned char *right, uint64_t right_length);

int pyr_native_bytes_base64(PyrBytes *out, const unsigned char *input, uint64_t length);

#endif
