#define _GNU_SOURCE
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "string_owner.h"

/* Private interface with the generated LLVM. The view never owns its address. */
typedef struct {
    const unsigned char *data;
    uint64_t length, kind, auxiliary;
} StringView;

typedef struct {
    StringView view;
    void *allocation;
} NativeString;

typedef struct {
    const unsigned char *data;
    const void *offsets;
    uint64_t length, bytes, offset_width;
} IndexedRoot;

_Static_assert(sizeof(StringView) == 32 && _Alignof(StringView) == 8, "unexpected view layout");
_Static_assert(sizeof(NativeString) == 40 && offsetof(NativeString, allocation) == 32,
               "unexpected owned string layout");
_Static_assert(sizeof(IndexedRoot) == 40 && _Alignof(IndexedRoot) == 8, "unexpected index layout");

enum { IO_ERROR = 7, MEMORY_ERROR = 8, OVERFLOW_ERROR = 9 };
enum { ASCII = 9, UTF8 = 16, INDEXED = PYR_STRING_INDEXED, INDEX_STEP = 64 };
enum { DEFAULT = 0, COMPACT_UTF8 = 1, BUILD_INDEX = 2 };
static const unsigned char empty[1];

#ifdef PYR_STRING_COPY_TRACE
extern void pyr_test_copy_bytes(size_t read, size_t written);
#define TRACE_COPY(read, written) pyr_test_copy_bytes((read), (written))
#else
#define TRACE_COPY(read, written) ((void)0)
#endif

static StringView empty_view(uint64_t kind) { return (StringView){empty, 0, kind, 0}; }

static unsigned width(uint64_t kind) { return (unsigned)(kind & 7); }

static unsigned sequence_width(unsigned char first) {
    if (first < 0x80) return 1;
    if (first < 0xe0) return 2;
    if (first < 0xf0) return 3;
    return 4;
}

static const unsigned char *advance(const unsigned char *data, uint64_t count) {
    while (count--) data += sequence_width(*data);
    return data;
}

static const unsigned char *advance_indexed(const unsigned char *data, const unsigned char *end, uint64_t count) {
    /* UTF-8 continuation bytes have high bits 10. Count eight bytes at a
       time without reading past the backing allocation. */
    while (count >= 8 && end - data >= 8) {
        uint64_t block;
        memcpy(&block, data, sizeof block);
        uint64_t continuation = (block & ~(block << 1) & UINT64_C(0x8080808080808080)) >> 7;
        count -= 8 - ((continuation * UINT64_C(0x0101010101010101)) >> 56);
        data += 8;
    }
    while (data < end && (*data & 0xc0) == 0x80) ++data;
    return advance(data, count);
}

static const unsigned char *utf8_position(StringView input, uint64_t point) {
    if (point <= input.length / 2) return advance(input.data, point);
    const unsigned char *end = input.data + input.auxiliary;
    for (uint64_t n = input.length - point; n; --n) {
        do { --end; } while ((*end & 0xc0) == 0x80);
    }
    return end;
}

uint64_t pyr_native_utf8_offset(const unsigned char *data, uint64_t length, uint64_t bytes,
                               uint64_t point) {
    StringView view = {data, length, UTF8, bytes};
    return (uint64_t)(utf8_position(view, point) - data);
}

static const unsigned char *indexed_position(const IndexedRoot *root, uint64_t point) {
    if (point == root->length) return root->data + root->bytes;
    uint64_t entry = point / INDEX_STEP;
    uint64_t offset = root->offset_width == 4 ? ((const uint32_t *)root->offsets)[entry]
                                              : ((const uint64_t *)root->offsets)[entry];
    return advance_indexed(root->data + offset, root->data + root->bytes, point % INDEX_STEP);
}

static StringView direct(StringView input) {
    if (input.kind != INDEXED) return input;
    if (!input.length) return empty_view(UTF8);
    const IndexedRoot *root = (const IndexedRoot *)input.data;
    const unsigned char *data = indexed_position(root, input.auxiliary);
    const unsigned char *end = indexed_position(root, input.auxiliary + input.length);
    return (StringView){data, input.length, UTF8, (uint64_t)(end - data)};
}

static StringView window(StringView view, uint64_t start, uint64_t count) {
    uint64_t kind = view.kind;
    if (!count) {
        return empty_view(kind);
    } else if (kind == INDEXED) {
        view.length = count;
        view.auxiliary += start;
    } else if (kind == UTF8) {
        const unsigned char *first = utf8_position(view, start);
        const unsigned char *end = start + count == view.length ? view.data + view.auxiliary : advance(first, count);
        view = (StringView){first, count, kind, (uint64_t)(end - first)};
    } else {
        view = (StringView){view.data + start * width(kind), count, kind, count * width(kind)};
    }
    return view;
}

void pyr_native_string_window(NativeString *out, const unsigned char *data, uint64_t length,
                              uint64_t kind, uint64_t auxiliary, uint64_t start, uint64_t count) {
    *out = (NativeString){window((StringView){data, length, kind, auxiliary}, start, count), NULL};
}

static uint32_t unit(const unsigned char *p, unsigned bytes) {
    uint16_t half;
    uint32_t full;
    switch (bytes) {
        case 1: return *p;
        case 2: memcpy(&half, p, sizeof half); return half;
        default: memcpy(&full, p, sizeof full); return full;
    }
}

static void store_unit(unsigned char *p, unsigned bytes, uint32_t value) {
    if (bytes == 1) *p = (unsigned char)value;
    else if (bytes == 2) {
        uint16_t narrow = (uint16_t)value;
        memcpy(p, &narrow, sizeof narrow);
    } else {
        memcpy(p, &value, sizeof value);
    }
}

static unsigned utf8_width(uint32_t cp) {
    return 1 + (cp > 0x7f) + (cp > 0x7ff) + (cp > 0xffff);
}

static unsigned encode(unsigned char *dst, uint32_t cp) {
    if (cp <= 0x7f) { dst[0] = cp; return 1; }
    if (cp <= 0x7ff) {
        dst[0] = 0xc0 | (cp >> 6); dst[1] = 0x80 | (cp & 0x3f); return 2;
    }
    if (cp <= 0xffff) {
        dst[0] = 0xe0 | (cp >> 12); dst[1] = 0x80 | ((cp >> 6) & 0x3f);
        dst[2] = 0x80 | (cp & 0x3f); return 3;
    }
    dst[0] = 0xf0 | (cp >> 18); dst[1] = 0x80 | ((cp >> 12) & 0x3f);
    dst[2] = 0x80 | ((cp >> 6) & 0x3f); dst[3] = 0x80 | (cp & 0x3f); return 4;
}

static uint32_t next_utf8(const unsigned char **data) {
    const unsigned char *p = *data;
    unsigned n = sequence_width(*p);
    *data += n;
    if (n == 1) return *p;
    uint32_t cp = *p & (0x7f >> n);
    for (unsigned i = 1; i < n; ++i) cp = (cp << 6) | (p[i] & 0x3f);
    return cp;
}

static uint32_t next_unit(const unsigned char **data, unsigned bytes) {
    if (!bytes) return next_utf8(data);
    uint32_t result = unit(*data, bytes);
    *data += bytes;
    return result;
}

uint32_t pyr_native_string_codepoint(const unsigned char *data, uint64_t length, uint64_t kind,
                                    uint64_t auxiliary, uint64_t position) {
    if (kind == INDEXED) {
        data = indexed_position((const IndexedRoot *)data, auxiliary + position);
        return next_utf8(&data);
    }
    if (kind == UTF8) {
        data = utf8_position((StringView){data, length, kind, auxiliary}, position);
        return next_utf8(&data);
    }
    unsigned w = width(kind);
    return unit(data + position * w, w);
}

static int checked_add(size_t a, size_t b, size_t *sum) {
    if (a > (size_t)PTRDIFF_MAX || b > (size_t)PTRDIFF_MAX - a) return MEMORY_ERROR;
    *sum = a + b;
    return 0;
}

static int storage_bytes(uint64_t length, unsigned bytes, size_t *result) {
    if (length > (uint64_t)PTRDIFF_MAX / bytes) return MEMORY_ERROR;
    *result = (size_t)length * bytes;
    return 0;
}

static int utf8_bytes(StringView view, size_t *size) {
    if (view.kind == UTF8 || view.kind == ASCII) {
        *size = (size_t)view.auxiliary;
        return 0;
    }
    const unsigned char *src = view.data;
    unsigned w = width(view.kind);
    size_t result = 0;
    for (uint64_t i = 0; i < view.length; ++i) {
        if (checked_add(result, utf8_width(next_unit(&src, w)), &result)) return MEMORY_ERROR;
    }
    *size = result;
    return 0;
}

static void copy_units(unsigned char *dst, unsigned wide, StringView src) {
    if (!src.length) return;
    unsigned narrow = width(src.kind);
    if (wide == narrow || (!wide && src.kind == ASCII)) {
        size_t bytes = (size_t)src.auxiliary;
        memcpy(dst, src.data, bytes);
        TRACE_COPY(bytes, bytes);
        return;
    }
    const unsigned char *data = src.data;
    unsigned char *start = dst;
    for (uint64_t i = 0; i < src.length; ++i) {
        uint32_t cp = next_unit(&data, narrow);
        if (!wide) dst += encode(dst, cp);
        else { store_unit(dst, wide, cp); dst += wide; }
    }
    TRACE_COPY((size_t)src.auxiliary, (size_t)(dst - start));
    (void)start;
}

#ifdef PYR_EXPLICIT_ERROR_MESSAGES
typedef struct {
    unsigned char *data;
    size_t bytes;
} ErrorMessage;

/* A pending error owns its message independently of the source string. */
int pyr_native_prepare_error_message(ErrorMessage *out, const unsigned char *data,
                                     uint64_t length, uint64_t kind, uint64_t auxiliary) {
    *out = (ErrorMessage){0};
    StringView view = direct((StringView){data, length, kind, auxiliary});
    size_t bytes;
    if (utf8_bytes(view, &bytes)) return MEMORY_ERROR;
    if (!bytes) return 0;
    unsigned char *copy = malloc(bytes);
    if (!copy) return MEMORY_ERROR;
    copy_units(copy, 0, view);
    *out = (ErrorMessage){copy, bytes};
    return 0;
}

void pyr_native_drop_error_message(ErrorMessage *message) {
    free(message->data);
    *message = (ErrorMessage){0};
}

void pyr_native_report_value_error(const char *path, unsigned line, ErrorMessage *message) {
    fprintf(stderr, "%s:%u: ValueError: ", path, line);
    if (message->bytes) fwrite(message->data, 1, message->bytes, stderr);
    fputc('\n', stderr);
    pyr_native_drop_error_message(message);
}
#endif

/* Returns NULL if the optional acceleration cannot be installed. */
static IndexedRoot *allocate_indexed(uint64_t length, size_t bytes) {
    size_t width = bytes <= UINT32_MAX ? 4 : 8;
    size_t count = length / INDEX_STEP + (length % INDEX_STEP != 0);
    size_t index, total, pad = (width - bytes % width) % width;
    if (storage_bytes(count, (unsigned)width, &index) || checked_add(sizeof(IndexedRoot), bytes, &total)
        || checked_add(total, pad, &total) || checked_add(total, index, &total)) return NULL;
    IndexedRoot *root = malloc(total);
    if (!root) return NULL;
    unsigned char *body = (unsigned char *)(root + 1);
    *root = (IndexedRoot){body, body + bytes + pad, length, bytes, width};
    return root;
}

static void build_offsets(IndexedRoot *root) {
    const unsigned char *point = root->data;
    uint64_t count = root->length / INDEX_STEP + (root->length % INDEX_STEP != 0);
    for (uint64_t i = 0; i < count; ++i) {
        uint64_t offset = (uint64_t)(point - root->data);
        if (root->offset_width == 4) ((uint32_t *)root->offsets)[i] = (uint32_t)offset;
        else ((uint64_t *)root->offsets)[i] = offset;
        if (i + 1 < count) point = advance(point, INDEX_STEP);
    }
}

static uint64_t concat_kind(StringView a, StringView b, unsigned policy) {
    if (a.kind == ASCII && b.kind == ASCII) return ASCII;
    if (policy == DEFAULT && a.kind == b.kind && width(a.kind)) return a.kind;
    return UTF8;
}

static int encoded_bytes(StringView view, unsigned w, size_t *bytes) {
    return w ? storage_bytes(view.length, w, bytes) : utf8_bytes(view, bytes);
}

static int concat_owned(NativeString *out, const unsigned char *ap, uint64_t al, uint64_t ak,
                        uint64_t ax, const unsigned char *bp, uint64_t bl, uint64_t bk,
                        uint64_t bx, unsigned policy) {
    *out = (NativeString){empty_view(ASCII), NULL};
    if (bl > (uint64_t)INT64_MAX || al > (uint64_t)INT64_MAX - bl) return OVERFLOW_ERROR;
    uint64_t total = al + bl;
    StringView a = direct((StringView){ap, al, ak, ax}), b = direct((StringView){bp, bl, bk, bx});
    uint64_t kind = concat_kind(a, b, policy);
    unsigned w = width(kind);
    if (!total) { out->view = empty_view(kind); return 0; }
    size_t leading, trailing, bytes;
    if (encoded_bytes(a, w, &leading) || encoded_bytes(b, w, &trailing) ||
        checked_add(leading, trailing, &bytes)) return MEMORY_ERROR;
    IndexedRoot *root = policy == BUILD_INDEX && kind == UTF8 && total > INDEX_STEP && bytes != total
                        ? allocate_indexed(total, bytes) : NULL;
    unsigned char *data = root ? (unsigned char *)root->data : malloc(bytes);
    if (!data) return MEMORY_ERROR;
    copy_units(data, w, a);
    copy_units(data + leading, w, b);
    if (root) {
        build_offsets(root);
        *out = (NativeString){{(const unsigned char *)root, total, INDEXED, 0}, root};
    } else {
        *out = (NativeString){{data, total, kind, bytes}, data};
    }
    return 0;
}

int pyr_native_string_concat(NativeString *out, const unsigned char *ap, uint64_t al, uint64_t ak,
                             uint64_t ax, const unsigned char *bp, uint64_t bl, uint64_t bk,
                             uint64_t bx, unsigned policy) {
    return concat_owned(out, ap, al, ak, ax, bp, bl, bk, bx, policy);
}

#ifdef PYR_REFERENCE_LIST_STRINGS
int pyr_native_string_concat_shared(PyrKeyView *out, const unsigned char *ap, uint64_t al,
                                    uint64_t ak, uint64_t ax, const unsigned char *bp, uint64_t bl,
                                    uint64_t bk, uint64_t bx, unsigned policy) {
    *out = (PyrKeyView){empty, 0, ASCII, 0, NULL};
    if (bl > (uint64_t)INT64_MAX || al > (uint64_t)INT64_MAX - bl) return OVERFLOW_ERROR;
    uint64_t total = al + bl;
    StringView a = direct((StringView){ap, al, ak, ax}), b = direct((StringView){bp, bl, bk, bx});
    uint64_t kind = concat_kind(a, b, policy);
    if (!total) { out->kind = kind; return 0; }
    unsigned w = width(kind);
    size_t leading, trailing, bytes;
    if (encoded_bytes(a, w, &leading) || encoded_bytes(b, w, &trailing) ||
        checked_add(leading, trailing, &bytes)) return MEMORY_ERROR;

    PyrSharedString *owner = NULL;
    IndexedRoot *indexed = NULL;
    unsigned char *data = NULL;
    if (policy == BUILD_INDEX && kind == UTF8 && total > INDEX_STEP && bytes != total) {
        unsigned offset_width = bytes <= UINT32_MAX ? 4 : 8;
        size_t count = total / INDEX_STEP + (total % INDEX_STEP != 0);
        size_t pad = (offset_width - bytes % offset_width) % offset_width;
        size_t offset_bytes, allocation;
        if (!storage_bytes(count, offset_width, &offset_bytes) &&
            !checked_add(sizeof(IndexedRoot), bytes, &allocation) &&
            !checked_add(allocation, pad, &allocation) &&
            !checked_add(allocation, offset_bytes, &allocation)) {
            owner = pyr_shared_string_alloc(allocation);
        }
        if (owner) {
            indexed = (IndexedRoot *)owner->body;
            data = (unsigned char *)(indexed + 1);
            *indexed = (IndexedRoot){data, data + bytes + pad, total, bytes, offset_width};
        }
    }
    if (!owner) {
        owner = pyr_shared_string_alloc(bytes);
        if (!owner) return MEMORY_ERROR;
        data = owner->body;
    }
    copy_units(data, w, a);
    copy_units(data + leading, w, b);
    if (indexed) {
        build_offsets(indexed);
        *out = (PyrKeyView){(const unsigned char *)indexed, total, INDEXED, 0, pyr_shared_string_token(owner)};
    } else {
        *out = (PyrKeyView){data, total, kind, bytes, pyr_shared_string_token(owner)};
    }
    owner->whole = *out;
    return 0;
}

int pyr_native_string_range_start(const PyrKeyView *whole, const PyrKeyView *view, uint64_t *start) {
    if (view->kind != whole->kind || view->length > whole->length) return 0;
    if (whole->kind == INDEXED) {
        if (view->data != whole->data) return 0;
        *start = view->auxiliary;
    } else {
        uintptr_t base = (uintptr_t)whole->data, address = (uintptr_t)view->data;
        if (address < base || address - base > whole->auxiliary ||
            view->auxiliary > whole->auxiliary - (address - base)) return 0;
        uint64_t offset = address - base;
        if (whole->kind == UTF8) {
            const unsigned char *point = whole->data;
            *start = 0;
            while (point < view->data) {
                point += sequence_width(*point);
                ++*start;
            }
            if (point != view->data) return 0;
        } else {
            unsigned unit_width = width(whole->kind);
            if (!unit_width || offset % unit_width) return 0;
            *start = offset / unit_width;
        }
    }
    if (*start > whole->length - view->length) return 0;
    StringView check = window((StringView){whole->data, whole->length, whole->kind, whole->auxiliary},
                              *start, view->length);
    return check.data == view->data && check.auxiliary == view->auxiliary;
}

void pyr_native_string_range_view(PyrKeyView *out, const PyrKeyView *whole,
                                  uint64_t start, uint64_t length) {
    StringView source = {whole->data, whole->length, whole->kind, whole->auxiliary};
    StringView view = window(source, start, length);
    *out = (PyrKeyView){view.data, view.length, view.kind, view.auxiliary, whole->owner};
}
#endif

int pyr_native_string_concat_direct(NativeString *out, const unsigned char *a, uint64_t an, uint64_t ab,
                                    const unsigned char *b, uint64_t bn, uint64_t bb, uint64_t kind) {
    *out = (NativeString){empty_view(kind), NULL};
    if (bn > (uint64_t)INT64_MAX || an > (uint64_t)INT64_MAX - bn) return OVERFLOW_ERROR;
    size_t bytes;
    if (checked_add(ab, bb, &bytes)) return MEMORY_ERROR;
    if (!bytes) return 0;
    unsigned char *data = malloc(bytes);
    if (!data) return MEMORY_ERROR;
    if (ab) memcpy(data, a, ab);
    if (bb) memcpy(data + ab, b, bb);
    TRACE_COPY(bytes, bytes);
    *out = (NativeString){{data, an + bn, kind, bytes}, data};
    return 0;
}

int pyr_native_string_copy(NativeString *out, const unsigned char *data, uint64_t len, uint64_t kind,
                           uint64_t auxiliary) {
    *out = (NativeString){empty_view(kind == INDEXED ? UTF8 : kind), NULL};
    if (!len) return 0;
    StringView view = direct((StringView){data, len, kind, auxiliary});
    size_t bytes;
    if (view.kind == UTF8) {
        if (checked_add(view.auxiliary, 0, &bytes)) return MEMORY_ERROR;
    } else if (storage_bytes(len, width(view.kind), &bytes)) return MEMORY_ERROR;
    unsigned char *allocation = malloc(bytes);
    if (!allocation) return MEMORY_ERROR;
    memcpy(allocation, view.data, bytes);
    TRACE_COPY(bytes, bytes);
    *out = (NativeString){{allocation, len, view.kind, bytes}, allocation};
    return 0;
}

void pyr_native_string_direct_view(PyrKeyView *out, const unsigned char *data, uint64_t length,
                                  uint64_t kind, uint64_t auxiliary) {
    StringView view = direct((StringView){data, length, kind, auxiliary});
    *out = (PyrKeyView){view.data, view.length, view.kind, view.auxiliary, NULL};
}

int pyr_native_string_copy_window(NativeString *out, const unsigned char *data, uint64_t length,
                                 uint64_t kind, uint64_t auxiliary, uint64_t start, uint64_t count) {
    StringView view = window((StringView){data, length, kind, auxiliary}, start, count);
    return pyr_native_string_copy(out, view.data, view.length, view.kind, view.auxiliary);
}

int pyr_native_string_concat_window(NativeString *out, const unsigned char *ap, uint64_t al, uint64_t ak,
                                    uint64_t ax, const unsigned char *bp, uint64_t bl, uint64_t bk,
                                    uint64_t bx, uint64_t lower, uint64_t upper) {
    *out = (NativeString){empty_view(ASCII), NULL};
    if (bl > (uint64_t)INT64_MAX || al > (uint64_t)INT64_MAX - bl) return OVERFLOW_ERROR;
    StringView a = direct((StringView){ap, al, ak, ax}), b = direct((StringView){bp, bl, bk, bx});
    uint64_t kind = concat_kind(a, b, DEFAULT);
    out->view.kind = kind;
    if (al + bl == 0) return 0;
    unsigned w = width(kind);
    size_t leading, trailing, bytes;
    if (encoded_bytes(a, w, &leading) || encoded_bytes(b, w, &trailing) ||
        checked_add(leading, trailing, &bytes)) return MEMORY_ERROR;
    /* Preserve the original checked allocation without writing unused bytes. */
    void *temporary = malloc(bytes);
    if (!temporary) return MEMORY_ERROR;
    uint64_t start_a = lower < al ? lower : al, end_a = upper < al ? upper : al;
    uint64_t start_b = lower > al ? lower - al : 0, end_b = upper > al ? upper - al : 0;
    if (start_b > bl) start_b = bl;
    if (end_b > bl) end_b = bl;
    a = window(a, start_a, end_a - start_a);
    b = window(b, start_b, end_b - start_b);
    uint64_t count = a.length + b.length;
    int result = 0;
    if (count) {
        /* These ranges are contained in the checked full inputs. */
        if (encoded_bytes(a, w, &leading) || encoded_bytes(b, w, &trailing)) {
            result = MEMORY_ERROR + 256;
        } else {
            unsigned char *data = malloc(leading + trailing);
            if (!data) result = MEMORY_ERROR + 256;
            else {
                copy_units(data, w, a);
                copy_units(data + leading, w, b);
                *out = (NativeString){{data, count, kind, leading + trailing}, data};
            }
        }
    }
    free(temporary);
    return result;
}

int pyr_native_utf8_concat_window(NativeString *out, const unsigned char *ap, uint64_t al, uint64_t ax,
                                  const unsigned char *bp, uint64_t bl, uint64_t bk, uint64_t bx,
                                  uint64_t bounds) {
    uint64_t lower = bounds >> 32, upper = bounds & UINT32_MAX;
    if (upper > al || bl != 1 || bk == INDEXED || (!width(bk) && bk != UTF8))
        return pyr_native_string_concat_window(out, ap, al, UTF8, ax, bp, bl, bk, bx, lower, upper);
    *out = (NativeString){empty_view(UTF8), NULL};
    if (al >= INT64_MAX) return OVERFLOW_ERROR;
    size_t trailing = bk == UTF8 || bk == ASCII ? (size_t)bx : utf8_width(unit(bp, width(bk)));
    size_t bytes;
    if (checked_add(ax, trailing, &bytes)) return MEMORY_ERROR;
    void *temporary = malloc(bytes);
    if (!temporary) return MEMORY_ERROR;
    const unsigned char *first = advance(ap, lower);
    const unsigned char *end = advance(first, upper - lower);
    size_t copied = (size_t)(end - first);
    unsigned char *data = copied ? malloc(copied) : NULL;
    if (data) {
        memcpy(data, first, copied);
        TRACE_COPY(copied, copied);
        *out = (NativeString){{data, upper - lower, UTF8, copied}, data};
    }
    free(temporary);
    return copied && !data ? MEMORY_ERROR + 256 : 0;
}

int pyr_native_string_compare(const unsigned char *a, uint64_t an, uint64_t ak, uint64_t ax,
                              const unsigned char *b, uint64_t bn, uint64_t bk, uint64_t bx,
                              int equal_only) {
    if (equal_only && an != bn) return 1;
    StringView x = direct((StringView){a, an, ak, ax}), y = direct((StringView){b, bn, bk, bx});
    unsigned aw = width(x.kind), bw = width(y.kind);
    uint64_t n = an < bn ? an : bn;
    if ((!aw || x.kind == ASCII) && (!bw || y.kind == ASCII)) {
        size_t bytes = x.auxiliary < y.auxiliary ? x.auxiliary : y.auxiliary;
        int order = bytes ? memcmp(x.data, y.data, bytes) : 0;
        return order ? order : (x.auxiliary > y.auxiliary) - (x.auxiliary < y.auxiliary);
    }
    if (aw == bw && (aw == 1 || equal_only)) {
        int order = n ? memcmp(x.data, y.data, (size_t)n * aw) : 0;
        if (order) return order;
    } else {
        for (uint64_t i = 0; i < n; ++i) {
            uint32_t u = next_unit(&x.data, aw), v = next_unit(&y.data, bw);
            if (u != v) return u < v ? -1 : 1;
        }
    }
    return (an > bn) - (an < bn);
}

int pyr_native_utf8_print(const unsigned char *data, uint64_t bytes) {
    flockfile(stdout);
    int failed = (bytes && fwrite_unlocked(data, 1, (size_t)bytes, stdout) != bytes)
                 || putc_unlocked('\n', stdout) == EOF || fflush_unlocked(stdout) == EOF;
    funlockfile(stdout);
    return failed ? IO_ERROR : 0;
}

int pyr_native_string_print(const unsigned char *data, uint64_t length, uint64_t kind, uint64_t auxiliary) {
    StringView input = direct((StringView){data, length, kind, auxiliary});
    if (input.kind == ASCII || input.kind == UTF8) return pyr_native_utf8_print(input.data, input.auxiliary);
    unsigned char chunk[1024];
    unsigned used = 0, w = width(input.kind);
    for (uint64_t i = 0; i < length; ++i) {
        used += encode(chunk + used, next_unit(&input.data, w));
        if (used > sizeof chunk - 4) {
            if (fwrite(chunk, 1, used, stdout) != used) return IO_ERROR;
            used = 0;
        }
    }
    if (used && fwrite(chunk, 1, used, stdout) != used) return IO_ERROR;
    if (fputc('\n', stdout) == EOF || fflush(stdout) == EOF) return IO_ERROR;
    return 0;
}
