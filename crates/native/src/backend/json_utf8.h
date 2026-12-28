#ifndef PYR_JSON_UTF8_H
#define PYR_JSON_UTF8_H

static inline unsigned encode_utf8(unsigned code, unsigned char out[4]) {
    if (code < 0x80) {
        out[0] = (unsigned char)code;
        return 1;
    }
    unsigned width = code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    for (unsigned index = width - 1; index != 0; --index) {
        out[index] = (unsigned char)(0x80 | (code & 0x3f));
        code >>= 6;
    }
    out[0] = (unsigned char)((width == 2 ? 0xc0 : width == 3 ? 0xe0 : 0xf0) | code);
    return width;
}

#endif
