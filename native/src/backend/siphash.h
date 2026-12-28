#ifndef PYR_SIPHASH_H
#define PYR_SIPHASH_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint64_t v0, v1, v2, v3, bytes, tail;
    unsigned pending;
} PyrSipHash;

static inline uint64_t pyr_sip_rotate(uint64_t x, unsigned n) {
    return (x << n) | (x >> (64 - n));
}

static inline void pyr_sip_round(PyrSipHash *h) {
    h->v0 += h->v1;
    h->v1 = pyr_sip_rotate(h->v1, 13) ^ h->v0;
    h->v0 = pyr_sip_rotate(h->v0, 32);
    h->v2 += h->v3;
    h->v3 = pyr_sip_rotate(h->v3, 16) ^ h->v2;
    h->v0 += h->v3;
    h->v3 = pyr_sip_rotate(h->v3, 21) ^ h->v0;
    h->v2 += h->v1;
    h->v1 = pyr_sip_rotate(h->v1, 17) ^ h->v2;
    h->v2 = pyr_sip_rotate(h->v2, 32);
}

static inline void pyr_sip_block(PyrSipHash *h, uint64_t block) {
    h->v3 ^= block;
    pyr_sip_round(h);
    pyr_sip_round(h);
    h->v0 ^= block;
}

static inline PyrSipHash pyr_sip_new(uint64_t lo, uint64_t hi) {
    return (PyrSipHash){
        lo ^ UINT64_C(0x736f6d6570736575), hi ^ UINT64_C(0x646f72616e646f6d),
        lo ^ UINT64_C(0x6c7967656e657261), hi ^ UINT64_C(0x7465646279746573), 0, 0, 0
    };
}

static inline void pyr_sip_write(PyrSipHash *h, const unsigned char *data, size_t len) {
    h->bytes += len;
    while (len && h->pending) {
        h->tail |= (uint64_t)*data++ << (8 * h->pending++);
        --len;
        if (h->pending == 8) {
            pyr_sip_block(h, h->tail);
            h->pending = 0;
            h->tail = 0;
        }
    }
    while (len >= 8) {
        uint64_t block = 0;
        for (unsigned i = 0; i < 8; ++i) block |= (uint64_t)data[i] << (8 * i);
        pyr_sip_block(h, block);
        data += 8;
        len -= 8;
    }
    while (len--) h->tail |= (uint64_t)*data++ << (8 * h->pending++);
}

static inline uint64_t pyr_sip_finish(PyrSipHash *h) {
    pyr_sip_block(h, h->tail | ((h->bytes & 255) << 56));
    h->v2 ^= 255;
    for (unsigned i = 0; i < 4; ++i) pyr_sip_round(h);
    return h->v0 ^ h->v1 ^ h->v2 ^ h->v3;
}

#endif
