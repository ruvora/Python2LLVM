#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "json_scalar_output.h"
#include "json_utf8.h"
#include "list_support.h"
#include <float.h>
#include <locale.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define OUTPUT_LIMIT ((size_t)64 * 1024 * 1024)
#define FIELD_LIMIT 64

#if defined(PYR_SERVICE_JSON_OUTPUT) && defined(__SSE2__)
#include <emmintrin.h>
#endif
#ifdef PYR_SERVICE_JSON_OUTPUT
#include "string_owner.h"
extern size_t pyr_native_service_format_float(double value, unsigned char *out);
#define FIXED_OUTPUT(ptr, length, mode) { .data = ptr, .capacity = length, .fastapi = mode }
#else
#define FIXED_OUTPUT(data, length, fastapi) {data, 0, length, fastapi}
#endif

typedef struct {
    unsigned char *data;
    size_t length;
    size_t capacity;
    int fastapi;
#ifdef PYR_SERVICE_JSON_OUTPUT
    size_t initial_capacity;
    int allocation_failed;
#endif
} Output;

#ifdef PYR_SERVICE_JSON_OUTPUT
static __attribute__((noinline)) int grow_output(Output *out, size_t required) {
    size_t capacity = out->capacity ? out->capacity * 2 : out->initial_capacity;
    if (capacity < required) capacity = required;
    if (capacity > OUTPUT_LIMIT) capacity = OUTPUT_LIMIT;
    unsigned char *data = realloc(out->data, capacity);
    if (data == NULL) {
        out->allocation_failed = 1;
        return 0;
    }
    out->data = data;
    out->capacity = capacity;
    return 1;
}

static inline int reserve_output(Output *out, size_t length) {
    if (length == 0 || (out->data != NULL && length <= out->capacity - out->length)) return 1;
    if (length > OUTPUT_LIMIT - out->length) return 0;
    if (out->initial_capacity == 0) return out->data == NULL;
    return grow_output(out, out->length + length);
}

static inline int push(Output *out, const void *bytes, size_t length) {
#else
static int push(Output *out, const void *bytes, size_t length) {
#endif
#ifdef PYR_SERVICE_JSON_OUTPUT
    if (!reserve_output(out, length)) return 0;
#else
    if (length > OUTPUT_LIMIT - out->length
        || (out->data != NULL && length > out->capacity - out->length)) {
        return 0;
    }
#endif
    if (out->data != NULL) {
        memcpy(out->data + out->length, bytes, length);
    }
    out->length += length;
    return 1;
}

#ifdef PYR_SERVICE_JSON_OUTPUT
static size_t plain_prefix(const unsigned char *bytes, size_t length, int ascii_only) {
    size_t i = 0;
#ifdef __SSE2__
    const __m128i quote = _mm_set1_epi8('"');
    const __m128i slash = _mm_set1_epi8('\\');
    const __m128i control = _mm_set1_epi8(0x1f);
    for (; length - i >= 16; i += 16) {
        __m128i chunk = _mm_loadu_si128((const __m128i_u *)(bytes + i));
        __m128i special = _mm_or_si128(_mm_cmpeq_epi8(chunk, quote), _mm_cmpeq_epi8(chunk, slash));
        special = _mm_or_si128(special, _mm_cmpeq_epi8(_mm_min_epu8(chunk, control), chunk));
        if (ascii_only) special = _mm_or_si128(special, chunk);
        unsigned mask = (unsigned)_mm_movemask_epi8(special);
        if (mask != 0) return i + (size_t)__builtin_ctz(mask);
    }
#endif
    for (; i < length; ++i) {
        unsigned char byte = bytes[i];
        if (byte < 0x20 || byte == '"' || byte == '\\' || (ascii_only && byte >= 0x80)) break;
    }
    return i;
}
#endif

static int write_escaped(Output *out, const unsigned char *name, size_t length) {
    static const char hex[] = "0123456789abcdef";
    if (length > OUTPUT_LIMIT - out->length) {
        return 0;
    }
    for (size_t i = 0; i < length; ++i) {
#ifdef PYR_SERVICE_JSON_OUTPUT
        size_t plain = plain_prefix(name + i, length - i, 0);
        if (plain != 0 && !push(out, name + i, plain)) return 0;
        i += plain;
        if (i == length) break;
#endif
        unsigned char byte = name[i];
        if (byte == '"' || byte == '\\') {
            unsigned char escaped[] = {'\\', byte};
            if (!push(out, escaped, sizeof(escaped))) {
                return 0;
            }
        } else if (byte < 0x20) {
            unsigned char short_form = 0;
            if (out->fastapi) {
                switch (byte) {
                    case '\b': short_form = 'b'; break;
                    case '\f': short_form = 'f'; break;
                    case '\n': short_form = 'n'; break;
                    case '\r': short_form = 'r'; break;
                    case '\t': short_form = 't'; break;
                }
            }
            if (short_form) {
                unsigned char escaped[] = {'\\', short_form};
                if (!push(out, escaped, sizeof(escaped))) return 0;
                continue;
            }
            char escaped[] = {'\\', 'u', '0', '0', hex[byte >> 4], hex[byte & 15]};
            if (!push(out, escaped, sizeof(escaped))) {
                return 0;
            }
#ifndef PYR_SERVICE_JSON_OUTPUT
        } else if (!push(out, &byte, 1)) {
            return 0;
#endif
        }
    }
    return 1;
}

static int write_string_view(Output *out, const PyrKeyView *view) {
#ifdef PYR_SERVICE_JSON_OUTPUT
    if (view->kind == 9 || view->kind == 16 || view->kind == 1) {
        uint64_t length = view->kind == 1 ? view->length : view->auxiliary;
        if (length > OUTPUT_LIMIT - 2) return 0;
        if (plain_prefix(view->data, length, view->kind == 1) == length) {
            if (!reserve_output(out, length + 2)) return 0;
            if (out->data != NULL) {
                unsigned char *token = out->data + out->length;
                token[0] = '"';
                if (length != 0) memcpy(token + 1, view->data, length);
                token[length + 1] = '"';
            }
            out->length += length + 2;
            return 1;
        }
    }
#endif
    if (!push(out, "\"", 1)) {
        return 0;
    }
    if (view->kind == 9 || view->kind == 16) {
        if (!write_escaped(out, view->data, view->auxiliary)) {
            return 0;
        }
    } else {
        size_t width = view->kind;
        if ((width != 1 && width != 2 && width != 4) || view->length > OUTPUT_LIMIT - out->length) {
            return 0;
        }
        for (size_t i = 0; i < view->length; ++i) {
#ifdef PYR_SERVICE_JSON_OUTPUT
            // Width-one storage contains Unicode code points. Only ASCII runs
            // can be copied directly to UTF-8.
            if (width == 1) {
                size_t plain = plain_prefix(view->data + i, view->length - i, 1);
                if (plain != 0 && !push(out, view->data + i, plain)) return 0;
                i += plain;
                if (i == view->length) break;
            }
#endif
            uint32_t code = 0;
            memcpy(&code, view->data + i * width, width);
            if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
                return 0;
            }
            unsigned char unit[4];
            size_t size = encode_utf8(code, unit);
            if (!write_escaped(out, unit, size)) {
                return 0;
            }
        }
    }
    return push(out, "\"", 1);
}

static int write_integer(Output *out, int64_t value) {
    char buffer[20];
    char *end = buffer + sizeof(buffer);
    char *next = end;
    uint64_t magnitude = value < 0 ? 0 - (uint64_t)value : (uint64_t)value;
#ifdef PYR_SERVICE_JSON_OUTPUT
    static const char pairs[] =
        "00010203040506070809" "10111213141516171819" "20212223242526272829"
        "30313233343536373839" "40414243444546474849" "50515253545556575859"
        "60616263646566676869" "70717273747576777879" "80818283848586878889"
        "90919293949596979899";
    while (magnitude >= 100) {
        next -= 2;
        memcpy(next, pairs + 2 * (magnitude % 100), 2);
        magnitude /= 100;
    }
#endif
    do {
        *--next = (char)('0' + magnitude % 10);
        magnitude /= 10;
    } while (magnitude != 0);
    if (value < 0) {
        *--next = '-';
    }
    return push(out, next, (size_t)(end - next));
}

static enum PyrJsonStatus write_float(Output *out, int64_t bits) {
    double value;
    memcpy(&value, &bits, sizeof(value));
    if (!isfinite(value)) {
        return PYR_JSON_FLOAT_RANGE;
    }
#ifdef PYR_SERVICE_JSON_OUTPUT
    if (out->fastapi) {
        unsigned char formatted[32];
        size_t length = pyr_native_service_format_float(value, formatted);
        return push(out, formatted, length) ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
    }
#endif
    locale_t locale = newlocale(LC_NUMERIC_MASK, "C", (locale_t)0);
    if (locale == (locale_t)0) {
        return PYR_JSON_MEMORY;
    }
    locale_t previous = uselocale(locale);
    if (previous == (locale_t)0) {
        freelocale(locale);
        return PYR_JSON_MEMORY;
    }
    char buffer[32];
    int length;
    if (out->fastapi) {
        length = -1;
        for (int precision = 0; precision < DBL_DECIMAL_DIG; ++precision) {
            length = snprintf(buffer, sizeof(buffer), "%.*e", precision, value);
            if (length < 0 || (size_t)length >= sizeof(buffer) || strtod(buffer, NULL) == value) {
                break;
            }
        }
    } else {
        length = snprintf(buffer, sizeof(buffer), "%.*g", DBL_DECIMAL_DIG, value);
    }
    uselocale(previous);
    freelocale(locale);
    if (length < 0 || (size_t)length >= sizeof(buffer)) {
        return PYR_JSON_OUTPUT_LIMIT;
    }
    if (!out->fastapi) {
        const int written = push(out, buffer, (size_t)length)
            && (strpbrk(buffer, ".eE") != NULL || push(out, ".0", 2));
        return written ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
    }
    const char *exponent = strchr(buffer, 'e');
    if (exponent == NULL) {
        return PYR_JSON_OUTPUT_LIMIT;
    }
    const int power = (int)strtol(exponent + 1, NULL, 10);
    if (power < -4 || power >= 16) {
        return push(out, buffer, (size_t)length) ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
    }
    const char *significand = buffer;
    if (*significand == '-') {
        if (!push(out, "-", 1)) return PYR_JSON_OUTPUT_LIMIT;
        ++significand;
    }
    const int point = power + 1;
    if (point <= 0) {
        if (!push(out, "0.", 2)) return PYR_JSON_OUTPUT_LIMIT;
        for (int zero = point; zero < 0; ++zero) {
            if (!push(out, "0", 1)) return PYR_JSON_OUTPUT_LIMIT;
        }
    }
    int digits = 0;
    for (const char *digit = significand; digit < exponent; ++digit) {
        if (*digit == '.') continue;
        if (point > 0 && digits == point && !push(out, ".", 1)) return PYR_JSON_OUTPUT_LIMIT;
        if (!push(out, digit, 1)) return PYR_JSON_OUTPUT_LIMIT;
        ++digits;
    }
    if (point >= digits) {
        for (; digits < point; ++digits) {
            if (!push(out, "0", 1)) return PYR_JSON_OUTPUT_LIMIT;
        }
        if (!push(out, ".0", 2)) return PYR_JSON_OUTPUT_LIMIT;
    }
    return PYR_JSON_OK;
}

typedef struct {
    const PyrJsonScalar *values;
    const PyrKeyView *strings;
    size_t cursor, length;
} FieldValues;

static PyrJsonDiagnostic write_object(Output *out, const PyrJsonScalarField *fields,
                                      FieldValues *values, size_t count, unsigned depth) {
    if (count > FIELD_LIMIT || depth >= 16) {
        return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, out->length};
    }
    if (!push(out, "{", 1)) {
        return (PyrJsonDiagnostic){PYR_JSON_OUTPUT_LIMIT, out->length};
    }
    for (size_t i = 0; i < count; ++i) {
        if ((i != 0 && !push(out, ",", 1)) || !push(out, "\"", 1)
            || !write_escaped(out, fields[i].name, fields[i].name_length) || !push(out, "\":", 2)) {
            return (PyrJsonDiagnostic){PYR_JSON_OUTPUT_LIMIT, out->length};
        }
        if (fields[i].kind == PYR_JSON_RECORD) {
            PyrJsonDiagnostic child = write_object(out, fields[i].fields, values, fields[i].field_count, depth + 1);
            if (child.status != PYR_JSON_OK) {
                return child;
            }
            continue;
        }
        if (values->cursor >= values->length) {
            return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, out->length};
        }
        PyrJsonScalar value = values->values[values->cursor++];
        int written;
        if (value.presence == PYR_JSON_NULL && fields[i].nullable) {
            written = push(out, "null", 4);
        } else if (value.presence == PYR_JSON_VALUE && fields[i].kind == PYR_JSON_I64) {
            written = write_integer(out, value.value);
        } else if (value.presence == PYR_JSON_VALUE && fields[i].kind == PYR_JSON_F64) {
            enum PyrJsonStatus status = write_float(out, value.value);
            if (status != PYR_JSON_OK) {
                return (PyrJsonDiagnostic){status, i};
            }
            written = 1;
        } else if (value.presence == PYR_JSON_VALUE && fields[i].kind == PYR_JSON_STRING
                   && values->strings != NULL && value.value == (int64_t)values->cursor - 1) {
            written = write_string_view(out, &values->strings[value.value]);
        } else if (value.presence == PYR_JSON_VALUE && fields[i].kind == PYR_JSON_BOOL
                   && (value.value == 0 || value.value == 1)) {
            written = value.value ? push(out, "true", 4) : push(out, "false", 5);
        } else {
            return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, i};
        }
        if (!written) {
            return (PyrJsonDiagnostic){PYR_JSON_OUTPUT_LIMIT, out->length};
        }
    }
    if (!push(out, "}", 1)) {
        return (PyrJsonDiagnostic){PYR_JSON_OUTPUT_LIMIT, out->length};
    }
    return (PyrJsonDiagnostic){PYR_JSON_OK, out->length};
}

static PyrJsonDiagnostic write_model(PyrBytes *out, const PyrJsonScalarField *fields,
                                     const PyrJsonScalar *values, size_t count, size_t leaf_count,
                                      const PyrKeyView *strings, int fastapi) {
    *out = (PyrBytes){0};
    if (leaf_count > FIELD_LIMIT) {
        return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, 0};
    }
    Output size = { .fastapi = fastapi };
    FieldValues cursor = {values, strings, 0, leaf_count};
    PyrJsonDiagnostic status = write_object(&size, fields, &cursor, count, 0);
    if (status.status != PYR_JSON_OK) {
        return status;
    }
    if (cursor.cursor != leaf_count) {
        return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, size.length};
    }
    unsigned char *data = malloc(size.length);
    if (data == NULL) {
        return (PyrJsonDiagnostic){PYR_JSON_MEMORY, 0};
    }
    Output encoded = FIXED_OUTPUT(data, size.length, fastapi);
    cursor.cursor = 0;
    status = write_object(&encoded, fields, &cursor, count, 0);
    if (status.status != PYR_JSON_OK) {
        free(data);
        return status;
    }
    *out = (PyrBytes){data, encoded.length, data};
    return status;
}

PyrJsonDiagnostic pyr_json_write_scalars(PyrBytes *out, const PyrJsonScalarField *fields,
                                        const PyrJsonScalar *values, size_t count) {
    return write_model(out, fields, values, count, count, NULL, 0);
}

static int encode_record(PyrBytes *out, const PyrJsonScalarField *fields,
                         const PyrJsonScalar *values, size_t count, size_t leaf_count,
                         const PyrKeyView *strings, int fastapi) {
    enum { MEMORY_ERROR = 8, OVERFLOW_ERROR = 9, VALUE_ERROR = 10 };
    PyrJsonDiagnostic result = write_model(out, fields, values, count, leaf_count, strings, fastapi);
    switch (result.status) {
        case PYR_JSON_OK: return 0;
        case PYR_JSON_MEMORY: return MEMORY_ERROR;
        case PYR_JSON_OUTPUT_LIMIT: return OVERFLOW_ERROR;
        default: return VALUE_ERROR;
    }
}

int pyr_native_json_write_record(PyrBytes *out, const PyrJsonScalarField *fields,
                                 const PyrJsonScalar *values, size_t count, size_t leaf_count,
                                 const PyrKeyView *strings) {
    return encode_record(out, fields, values, count, leaf_count, strings, 0);
}

int pyr_native_service_json_write_record(PyrBytes *out, const PyrJsonScalarField *fields,
                                         const PyrJsonScalar *values, size_t count, size_t leaf_count,
                                         const PyrKeyView *strings) {
    return encode_record(out, fields, values, count, leaf_count, strings, 1);
}

static enum PyrJsonStatus write_layout(Output *out, const void *record, const PyrJsonLayoutField *fields,
                                       size_t count, unsigned depth, PyrJsonDirectString direct);

static enum PyrJsonStatus write_layout_list(Output *out, const PyrList *list, const PyrJsonLayoutField *field,
                                            unsigned depth, PyrJsonDirectString direct) {
    if (list == NULL || list->len > list->cap || list->len > OUTPUT_LIMIT / 2) {
        return PYR_JSON_OUTPUT_LIMIT;
    }
    if (!push(out, "[", 1)) {
        return PYR_JSON_OUTPUT_LIMIT;
    }
    for (size_t i = 0; i < list->len; ++i) {
        if (i != 0 && !push(out, ",", 1)) {
            return PYR_JSON_OUTPUT_LIMIT;
        }
        const void *item;
        memcpy(&item, (const unsigned char *)list->data + i * sizeof(item), sizeof(item));
        enum PyrJsonStatus result = write_layout(out, item, field->children, field->child_count, depth + 1, direct);
        if (result != PYR_JSON_OK) {
            return result;
        }
    }
    return push(out, "]", 1) ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
}

static enum PyrJsonStatus write_layout(Output *out, const void *record, const PyrJsonLayoutField *fields,
                                       size_t count, unsigned depth, PyrJsonDirectString direct) {
    if (record == NULL || depth >= 16 || count > FIELD_LIMIT) {
        return PYR_JSON_SCHEMA_LIMIT;
    }
    if (!push(out, "{", 1)) {
        return PYR_JSON_OUTPUT_LIMIT;
    }
    for (size_t i = 0; i < count; ++i) {
        const PyrJsonLayoutField *field = &fields[i];
#ifdef PYR_SERVICE_JSON_OUTPUT
        if (!push(out, field->name, field->name_length)) {
#else
        if ((i != 0 && !push(out, ",", 1)) || !push(out, "\"", 1)
            || !write_escaped(out, field->name, field->name_length) || !push(out, "\":", 2)) {
#endif
            return PYR_JSON_OUTPUT_LIMIT;
        }
        const unsigned char *address = (const unsigned char *)record + field->offset;
        if (field->nullable && *address == 0) {
            if (!push(out, "null", 4)) {
                return PYR_JSON_OUTPUT_LIMIT;
            }
            continue;
        }
        address += field->payload_offset;
        int written = 1;
        switch (field->kind) {
            case PYR_JSON_I64_LIST:
            case PYR_JSON_BOOL_LIST: {
                const PyrList *list;
                memcpy(&list, address, sizeof(list));
                if (list == NULL) {
                    return PYR_JSON_MODEL_TYPE;
                }
                written = push(out, "[", 1);
                for (size_t index = 0; written && index < list->len; ++index) {
                    if (index && !push(out, ",", 1)) {
                        return PYR_JSON_OUTPUT_LIMIT;
                    }
                    if (field->kind == PYR_JSON_I64_LIST) {
                        int64_t value;
                        memcpy(&value, (const int64_t *)list->data + index, sizeof(value));
                        written = write_integer(out, value);
                    } else {
                        const unsigned char value = ((const unsigned char *)list->data)[index];
                        written = value ? push(out, "true", 4) : push(out, "false", 5);
                    }
                }
                written = written && push(out, "]", 1);
                break;
            }
            case PYR_JSON_RECORD: {
                const void *child;
                memcpy(&child, address, sizeof(child));
                enum PyrJsonStatus result = write_layout(out, child, field->children, field->child_count, depth + 1, direct);
                if (result != PYR_JSON_OK) {
                    return result;
                }
                break;
            }
            case PYR_JSON_RECORD_LIST: {
                const PyrList *list;
                memcpy(&list, address, sizeof(list));
                enum PyrJsonStatus result = write_layout_list(out, list, field, depth + 1, direct);
                if (result != PYR_JSON_OK) {
                    return result;
                }
                break;
            }
            case PYR_JSON_I64:
            case PYR_JSON_F64: {
                int64_t bits;
                memcpy(&bits, address, sizeof(bits));
                if (field->kind == PYR_JSON_F64) {
                    enum PyrJsonStatus result = write_float(out, bits);
                    if (result != PYR_JSON_OK) {
                        return result;
                    }
                } else {
                    written = write_integer(out, bits);
                }
                break;
            }
            case PYR_JSON_BOOL:
                written = (*address & 1) ? push(out, "true", 4) : push(out, "false", 5);
                break;
            case PYR_JSON_STRING: {
                if (direct == NULL) {
                    return PYR_JSON_SCHEMA_LIMIT;
                }
                PyrKeyView source, view;
                memcpy(&source, address, sizeof(source));
#ifdef PYR_SERVICE_JSON_OUTPUT
                if (source.kind != PYR_STRING_INDEXED) {
                    written = write_string_view(out, &source);
                    break;
                }
#endif
                direct(&view, source.data, source.length, source.kind, source.auxiliary);
                written = write_string_view(out, &view);
                break;
            }
        }
        if (!written) {
            return PYR_JSON_OUTPUT_LIMIT;
        }
    }
    return push(out, "}", 1) ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
}

static enum PyrJsonStatus write_root(Output *out, const void *input, const PyrJsonLayoutField *fields,
                                    size_t count, PyrJsonDirectString direct, enum PyrJsonScalarKind kind) {
    if (kind == PYR_JSON_STRING) {
        return write_string_view(out, input) ? PYR_JSON_OK : PYR_JSON_OUTPUT_LIMIT;
    }
    if (kind == PYR_JSON_RECORD_LIST) {
        const PyrJsonLayoutField list = { .children = fields, .child_count = count };
        return write_layout_list(out, input, &list, 0, direct);
    }
    return write_layout(out, input, fields, count, 0, direct);
}

static int encode_root(PyrBytes *out, const void *input, const PyrJsonLayoutField *fields, size_t count,
                       PyrJsonDirectString direct, enum PyrJsonScalarKind kind, int fastapi) {
    enum { OVERFLOW_ERROR = 9 };
    *out = (PyrBytes){0};
#ifdef PYR_SERVICE_JSON_OUTPUT
    if (fastapi) {
        size_t capacity = 128;
        if (kind == PYR_JSON_RECORD_LIST) {
            // Estimate scalar payload bytes from the compiled shape. Keep the
            // allocation bounded for large lists and leave growth fallible.
            const PyrList *list = input;
            const size_t reserve_limit = 16 * 1024;
            size_t per_record = 2;
            for (size_t i = 0; i < count && i < FIELD_LIMIT; ++i) {
                size_t hint;
                switch (fields[i].kind) {
                    case PYR_JSON_STRING: hint = 16; break;
                    case PYR_JSON_F64: hint = 8; break;
                    case PYR_JSON_I64: hint = 4; break;
                    case PYR_JSON_BOOL: hint = 5; break;
                    default: hint = 1; break;
                }
                if (hint >= reserve_limit - per_record
                    || fields[i].name_length >= reserve_limit - per_record - hint) {
                    per_record = reserve_limit;
                    break;
                }
                per_record += fields[i].name_length + hint;
            }
            size_t records = list ? list->len : 0;
            capacity = records > reserve_limit / per_record ? reserve_limit : records * per_record;
            if (capacity < 512) capacity = 512;
        }
        Output encoded = { .fastapi = fastapi, .initial_capacity = capacity };
        enum PyrJsonStatus status = write_root(&encoded, input, fields, count, direct, kind);
        if (status == PYR_JSON_OK) {
            *out = (PyrBytes){encoded.data, encoded.length, encoded.data};
            return 0;
        }
        free(encoded.data);
        if (encoded.allocation_failed) return MEMORY_ERROR;
        return status == PYR_JSON_OUTPUT_LIMIT ? OVERFLOW_ERROR : VALUE_ERROR;
    }
#endif
    Output size = { .fastapi = fastapi };
    enum PyrJsonStatus status = write_root(&size, input, fields, count, direct, kind);
    if (status == PYR_JSON_OK) {
        unsigned char *data = malloc(size.length);
        if (data == NULL) {
            return MEMORY_ERROR;
        }
        Output encoded = FIXED_OUTPUT(data, size.length, fastapi);
        status = write_root(&encoded, input, fields, count, direct, kind);
        if (status == PYR_JSON_OK) {
            *out = (PyrBytes){data, encoded.length, data};
            return 0;
        }
        free(data);
    }
    return status == PYR_JSON_MEMORY ? MEMORY_ERROR : status == PYR_JSON_OUTPUT_LIMIT ? OVERFLOW_ERROR : VALUE_ERROR;
}

int pyr_native_json_write_layout(PyrBytes *out, const void *record, const PyrJsonLayoutField *fields,
                                size_t count, PyrJsonDirectString direct) {
    return encode_root(out, record, fields, count, direct, PYR_JSON_RECORD, 0);
}

int pyr_native_service_json_write_layout(PyrBytes *out, const void *record, const PyrJsonLayoutField *fields,
                                        size_t count, PyrJsonDirectString direct) {
    return encode_root(out, record, fields, count, direct, PYR_JSON_RECORD, 1);
}

int pyr_native_json_write_record_list(PyrBytes *out, const void *list, const PyrJsonLayoutField *fields,
                                     size_t count, PyrJsonDirectString direct) {
    return encode_root(out, list, fields, count, direct, PYR_JSON_RECORD_LIST, 1);
}

int pyr_native_json_write_string(PyrBytes *out, const unsigned char *data, uint64_t length,
                                 uint64_t kind, uint64_t auxiliary, PyrJsonDirectString direct) {
    PyrKeyView field;
    direct(&field, data, length, kind, auxiliary);
    return encode_root(out, &field, NULL, 0, direct, PYR_JSON_STRING, 1);
}
