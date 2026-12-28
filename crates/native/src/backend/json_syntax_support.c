#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "json_syntax.h"
#include "json_utf8.h"
#include <locale.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define DOCUMENT_LIMIT ((size_t)64 * 1024 * 1024)
#define STRING_LIMIT ((size_t)16 * 1024 * 1024)
#define DEPTH_LIMIT 64
#define NUMBER_LIMIT 256

typedef struct {
    const unsigned char *data;
    size_t length;
    size_t cursor;
    PyrJsonDiagnostic error;
} Scanner;

static int fail(Scanner *scanner, enum PyrJsonStatus status, size_t offset) {
    scanner->error = (PyrJsonDiagnostic){status, offset};
    return 0;
}

static int peek(const Scanner *scanner) {
    return scanner->cursor < scanner->length ? scanner->data[scanner->cursor] : -1;
}

static int take(Scanner *scanner, int byte) {
    if (peek(scanner) != byte) {
        return 0;
    }
    ++scanner->cursor;
    return 1;
}

static void skip_space(Scanner *scanner) {
    for (;;) {
        switch (peek(scanner)) {
            case ' ': case '\t': case '\r': case '\n':
                ++scanner->cursor;
                break;
            default:
                return;
        }
    }
}

static int hex_digit(int byte) {
    if ('0' <= byte && byte <= '9') {
        return byte - '0';
    }
    if ('a' <= (byte | 32) && (byte | 32) <= 'f') {
        return (byte | 32) - 'a' + 10;
    }
    return -1;
}

static int hex_quad(Scanner *scanner, unsigned *value) {
    *value = 0;
    for (unsigned i = 0; i < 4; ++i) {
        int digit = hex_digit(peek(scanner));
        if (digit < 0) {
            return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
        }
        *value = (*value << 4) | (unsigned)digit;
        ++scanner->cursor;
    }
    return 1;
}

static unsigned first_utf8_width(unsigned byte) {
    if (byte < 0x80) {
        return 1;
    }
    if (byte >= 0xc2 && byte <= 0xdf) {
        return 2;
    }
    if (byte >= 0xe0 && byte <= 0xef) {
        return 3;
    }
    if (byte >= 0xf0 && byte <= 0xf4) {
        return 4;
    }
    return 0;
}

static int utf8_width(Scanner *scanner, unsigned *width) {
    const size_t start = scanner->cursor;
    const unsigned first = scanner->data[start];
    *width = first_utf8_width(first);
    if (!*width || *width > scanner->length - start) {
        return fail(scanner, PYR_JSON_UTF8, start);
    }
    for (unsigned i = 1; i < *width; ++i) {
        unsigned byte = scanner->data[start + i];
        if (byte < 0x80 || byte > 0xbf) {
            return fail(scanner, PYR_JSON_UTF8, start);
        }
    }
    if (*width > 2) {
        unsigned second = scanner->data[start + 1];
        if ((first == 0xe0 && second < 0xa0) || (first == 0xed && second >= 0xa0)
            || (first == 0xf0 && second < 0x90) || (first == 0xf4 && second > 0x8f)) {
            return fail(scanner, PYR_JSON_UTF8, start);
        }
    }
    return 1;
}

static int escape_width(Scanner *scanner, unsigned *width, size_t start) {
    int byte = peek(scanner);
    if (byte < 0) {
        return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
    }
    ++scanner->cursor;
    switch (byte) {
        case '"': case '\\': case '/': case 'b': case 'f': case 'n': case 'r': case 't':
            *width = 1;
            return 1;
        case 'u':
            break;
        default:
            return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor - 1);
    }
    unsigned code;
    if (!hex_quad(scanner, &code)) {
        return 0;
    }
    if (code >= 0xd800 && code <= 0xdbff) {
        unsigned tail;
        if (!take(scanner, '\\') || !take(scanner, 'u')) {
            return fail(scanner, PYR_JSON_SYNTAX, start);
        }
        if (!hex_quad(scanner, &tail)) {
            return 0;
        }
        if (tail < 0xdc00 || tail > 0xdfff) {
            return fail(scanner, PYR_JSON_SYNTAX, start);
        }
        *width = 4;
        return 1;
    }
    if (code >= 0xdc00 && code <= 0xdfff) {
        return fail(scanner, PYR_JSON_SYNTAX, start);
    }
    *width = code < 0x80 ? 1 : code < 0x800 ? 2 : 3;
    return 1;
}

static int scan_string_size(Scanner *scanner, size_t *size) {
    ++scanner->cursor;
    size_t decoded = 0;
    for (;;) {
        const size_t start = scanner->cursor;
        const int byte = peek(scanner);
        unsigned width;
        if (take(scanner, '"')) {
            *size = decoded;
            return 1;
        }
        if (byte < 0x20) {
            return fail(scanner, PYR_JSON_SYNTAX, start);
        }
        if (take(scanner, '\\')) {
            if (!escape_width(scanner, &width, start)) {
                return 0;
            }
        } else {
            if (!utf8_width(scanner, &width)) {
                return 0;
            }
            scanner->cursor += width;
        }
        if (width > STRING_LIMIT - decoded) {
            return fail(scanner, PYR_JSON_STRING_LIMIT, start);
        }
        decoded += width;
    }
}

static int scan_string(Scanner *scanner) {
    size_t ignored;
    return scan_string_size(scanner, &ignored);
}

static int decimal(int byte) {
    return byte >= '0' && byte <= '9';
}

static int scan_digits(Scanner *scanner, size_t start) {
    if (!decimal(peek(scanner))) {
        return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
    }
    do {
        if (scanner->cursor - start >= NUMBER_LIMIT) {
            return fail(scanner, PYR_JSON_NUMBER_LIMIT, scanner->cursor);
        }
        ++scanner->cursor;
    } while (decimal(peek(scanner)));
    return 1;
}

static int scan_number(Scanner *scanner) {
    const size_t start = scanner->cursor;
    take(scanner, '-');
    if (!take(scanner, '0') && !scan_digits(scanner, start)) {
        return 0;
    }
    if (take(scanner, '.') && !scan_digits(scanner, start)) {
        return 0;
    }
    if (take(scanner, 'e') || take(scanner, 'E')) {
        if (!take(scanner, '+')) {
            take(scanner, '-');
        }
        return scan_digits(scanner, start);
    }
    return 1;
}

static int scan_value(Scanner *scanner, unsigned depth);

static int scan_container(Scanner *scanner, unsigned depth, int object) {
    if (depth == DEPTH_LIMIT) {
        return fail(scanner, PYR_JSON_DEPTH_LIMIT, scanner->cursor);
    }
    ++scanner->cursor;
    skip_space(scanner);
    const int close = object ? '}' : ']';
    if (take(scanner, close)) {
        return 1;
    }
    for (;;) {
        skip_space(scanner);
        if (object) {
            if (peek(scanner) != '"') {
                return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
            }
            if (!scan_string(scanner)) {
                return 0;
            }
            skip_space(scanner);
            if (!take(scanner, ':')) {
                return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
            }
        }
        if (!scan_value(scanner, depth + 1)) {
            return 0;
        }
        skip_space(scanner);
        if (take(scanner, close)) {
            return 1;
        }
        if (!take(scanner, ',')) {
            return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
        }
    }
}

static int scan_keyword(Scanner *scanner, const char *keyword) {
    for (const char *next = keyword; *next; ++next) {
        if (!take(scanner, *next)) {
            return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
        }
    }
    return 1;
}

static int scan_value(Scanner *scanner, unsigned depth) {
    skip_space(scanner);
    switch (peek(scanner)) {
        case '"': return scan_string(scanner);
        case '[': return scan_container(scanner, depth, 0);
        case '{': return scan_container(scanner, depth, 1);
        case 't': return scan_keyword(scanner, "true");
        case 'f': return scan_keyword(scanner, "false");
        case 'n': return scan_keyword(scanner, "null");
        case '-': return scan_number(scanner);
        default:
            if (decimal(peek(scanner))) {
                return scan_number(scanner);
            }
            return fail(scanner, PYR_JSON_SYNTAX, scanner->cursor);
    }
}

PyrJsonDiagnostic pyr_json_check_syntax(const unsigned char *data, size_t length) {
    if (length > DOCUMENT_LIMIT) {
        return (PyrJsonDiagnostic){PYR_JSON_DOCUMENT_LIMIT, DOCUMENT_LIMIT};
    }
    Scanner scanner = {.data = data, .length = length};
    if (!scan_value(&scanner, 0)) {
        return scanner.error;
    }
    skip_space(&scanner);
    if (scanner.cursor != length) {
        return (PyrJsonDiagnostic){PYR_JSON_SYNTAX, scanner.cursor};
    }
    return (PyrJsonDiagnostic){PYR_JSON_OK, length};
}

int64_t pyr_native_json_syntax_offset(const unsigned char *data, size_t length) {
    PyrJsonDiagnostic diagnostic = pyr_json_check_syntax(data, length);
    return diagnostic.status == PYR_JSON_OK ? -1 : (int64_t)diagnostic.offset;
}

#define SCALAR_FIELD_LIMIT 64

typedef struct {
    size_t start, end;
} ValueRange;

static int64_t pack_range(ValueRange range) {
    _Static_assert(DOCUMENT_LIMIT <= UINT32_MAX, "JSON range fits two 32-bit offsets");
    return (int64_t)(((uint64_t)range.start << 32) | range.end);
}

static ValueRange unpack_range(uint64_t range) {
    return (ValueRange){(size_t)(range >> 32), (size_t)(range & UINT32_MAX)};
}

/* Called only after the same input has been fully syntax-checked. */
static unsigned decoded_key_unit(Scanner *key, unsigned char out[4]) {
    static const unsigned char simple[] = {'"', '\\', '/', '\b', '\f', '\n', '\r', '\t'};
    if (take(key, '\\')) {
        int escape = peek(key);
        ++key->cursor;
        if (escape != 'u') {
            const char *escapes = "\"\\/bfnrt";
            out[0] = simple[strchr(escapes, escape) - escapes];
            return 1;
        }
        unsigned first;
        hex_quad(key, &first);
        if (first >= 0xd800 && first <= 0xdbff) {
            unsigned tail;
            key->cursor += 2;
            hex_quad(key, &tail);
            first = 0x10000 + ((first - 0xd800) << 10) + (tail - 0xdc00);
        }
        return encode_utf8(first, out);
    }
    unsigned width = first_utf8_width((unsigned)peek(key));
    memcpy(out, key->data + key->cursor, width);
    key->cursor += width;
    return width;
}

int pyr_native_json_materialize_string(PyrKeyView *out, const unsigned char *data,
                                       size_t length, uint64_t range, int nullable) {
    enum { MEMORY_ERROR = 8, VALUE_ERROR = 10, ASCII = 9, UTF8 = 16 };
    static const unsigned char empty[1];
    *out = (PyrKeyView){0};
    if (range == 0 && nullable) {
        return 0;
    }
    size_t start = (size_t)(range >> 32);
    size_t end = (size_t)(range & UINT32_MAX);
    if (start >= end || end > length || data[start] != '"') {
        return VALUE_ERROR;
    }
    Scanner token = {.data = data, .length = end, .cursor = start};
    size_t bytes;
    if (!scan_string_size(&token, &bytes) || token.cursor != end) {
        return VALUE_ERROR;
    }
    if (bytes == 0) {
        *out = (PyrKeyView){empty, 0, ASCII, 0, NULL};
        return 0;
    }
    unsigned char *storage = malloc(bytes);
    if (storage == NULL) {
        return MEMORY_ERROR;
    }
    token.cursor = start + 1;
    token.length = end - 1;
    size_t offset = 0, points = 0;
    while (token.cursor < token.length) {
        unsigned char unit[4];
        unsigned width = decoded_key_unit(&token, unit);
        memcpy(storage + offset, unit, width);
        offset += width;
        ++points;
    }
    *out = (PyrKeyView){storage, points, points == bytes ? ASCII : UTF8, bytes, storage};
    return 0;
}

static int matches_field(const unsigned char *data, size_t first, size_t end,
                         const PyrJsonScalarField *field) {
    Scanner key = {.data = data, .length = end, .cursor = first};
    size_t offset = 0;
    while (key.cursor < key.length) {
        unsigned char unit[4];
        unsigned count = decoded_key_unit(&key, unit);
        if (count > field->name_length - offset || memcmp(unit, field->name + offset, count) != 0) {
            return 0;
        }
        offset += count;
    }
    return offset == field->name_length;
}

static PyrJsonDiagnostic bind_float(const unsigned char *data, ValueRange range, PyrJsonScalar *out) {
    size_t length = range.end - range.start;
    char token[NUMBER_LIMIT + 1];
    if (length > NUMBER_LIMIT) {
        return (PyrJsonDiagnostic){PYR_JSON_NUMBER_LIMIT, range.start};
    }
    memcpy(token, data + range.start, length);
    token[length] = '\0';
    locale_t locale = newlocale(LC_NUMERIC_MASK, "C", (locale_t)0);
    if (locale == (locale_t)0) {
        return (PyrJsonDiagnostic){PYR_JSON_MEMORY, range.start};
    }
    char *end;
    double value = strtod_l(token, &end, locale);
    freelocale(locale);
    if (end != token + length) {
        return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, range.start};
    }
    if (!isfinite(value)) {
        return (PyrJsonDiagnostic){PYR_JSON_FLOAT_RANGE, range.start};
    }
    _Static_assert(sizeof(value) == sizeof(out->value), "binary64 JSON payload");
    out->presence = PYR_JSON_VALUE;
    memcpy(&out->value, &value, sizeof(value));
    return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
}

static PyrJsonDiagnostic bind_scalar(const unsigned char *data, ValueRange range,
                                     const PyrJsonScalarField *field, PyrJsonScalar *out) {
    size_t offset = range.start;
    unsigned first = data[offset];
    if (first == 'n' && field->nullable) {
        *out = (PyrJsonScalar){PYR_JSON_NULL, 0};
        return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
    }
    if (field->kind == PYR_JSON_BOOL && (first == 't' || first == 'f')) {
        *out = (PyrJsonScalar){PYR_JSON_VALUE, first == 't'};
        return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
    }
    if (field->kind == PYR_JSON_STRING && first == '"') {
        *out = (PyrJsonScalar){PYR_JSON_VALUE, pack_range(range)};
        return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
    }
    if (first != '-' && !decimal((int)first)) {
        return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, offset};
    }
    if (field->kind == PYR_JSON_F64) {
        return bind_float(data, range, out);
    }
    if (field->kind != PYR_JSON_I64) {
        return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, offset};
    }
    int negative = first == '-';
    size_t digit_start = offset + (size_t)negative;
    for (size_t i = digit_start; i < range.end; ++i) {
        if (!decimal(data[i])) {
            return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, offset};
        }
    }
    uint64_t limit = (uint64_t)INT64_MAX + (uint64_t)negative;
    uint64_t magnitude = 0;
    for (size_t i = digit_start; i < range.end; ++i) {
        uint64_t digit = (uint64_t)(data[i] - '0');
        if (magnitude > (limit - digit) / 10) {
            return (PyrJsonDiagnostic){PYR_JSON_INTEGER_RANGE, offset};
        }
        magnitude = magnitude * 10 + digit;
    }
    int64_t value = negative && magnitude == limit ? INT64_MIN
        : negative ? -(int64_t)magnitude : (int64_t)magnitude;
    *out = (PyrJsonScalar){PYR_JSON_VALUE, value};
    return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
}

typedef struct {
    PyrJsonScalar storage[SCALAR_FIELD_LIMIT];
    size_t length;
} PreparedFields;

static PyrJsonDiagnostic bind_object(const unsigned char *data, ValueRange range,
                                      const PyrJsonScalarField *fields, size_t field_count,
                                      int reject_unknown, unsigned depth, PreparedFields *prepared);

static PyrJsonDiagnostic bind_record_list(const unsigned char *data, ValueRange range,
                                          const PyrJsonScalarField *field, int reject_unknown, unsigned depth) {
    Scanner scan = {.data = data, .length = range.end, .cursor = range.start};
    if (!take(&scan, '[')) {
        return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, range.start};
    }
    skip_space(&scan);
    while (!take(&scan, ']')) {
        size_t start = scan.cursor;
        if (!scan_value(&scan, depth + 1)) {
            return scan.error;
        }
        PreparedFields scratch = {.length = 0};
        PyrJsonDiagnostic item = bind_object(data, (ValueRange){start, scan.cursor},
            field->fields, field->field_count, reject_unknown, depth + 1, &scratch);
        if (item.status != PYR_JSON_OK) {
            return item;
        }
        skip_space(&scan);
        if (take(&scan, ',')) {
            skip_space(&scan);
        }
    }
    return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
}

static PyrJsonDiagnostic bind_object(const unsigned char *data, ValueRange range,
                                      const PyrJsonScalarField *fields, size_t field_count,
                                      int reject_unknown, unsigned depth, PreparedFields *prepared) {
    if (field_count > SCALAR_FIELD_LIMIT || depth >= 16) {
        return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, range.start};
    }
    Scanner scan = {.data = data, .length = range.end, .cursor = range.start};
    skip_space(&scan);
    if (!take(&scan, '{')) {
        return (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, scan.cursor};
    }
    ValueRange last[SCALAR_FIELD_LIMIT] = {{0, 0}};
    skip_space(&scan);
    size_t close = scan.cursor;
    while (!take(&scan, '}')) {
        size_t key = scan.cursor;
        scan_string(&scan);
        size_t key_end = scan.cursor - 1;
        skip_space(&scan);
        take(&scan, ':');
        skip_space(&scan);
        size_t first = scan.cursor;
        scan_value(&scan, depth + 1);
        size_t field = 0;
        for (; field < field_count; ++field) {
            if (matches_field(data, key + 1, key_end, &fields[field])) {
                last[field] = (ValueRange){first, scan.cursor};
                break;
            }
        }
        if (field == field_count && reject_unknown) {
            return (PyrJsonDiagnostic){PYR_JSON_UNKNOWN_FIELD, key};
        }
        skip_space(&scan);
        close = scan.cursor;
        if (take(&scan, ',')) {
            skip_space(&scan);
        }
    }
    for (size_t i = 0; i < field_count; ++i) {
        if (fields[i].kind == PYR_JSON_RECORD) {
            if (last[i].end == 0) {
                return (PyrJsonDiagnostic){PYR_JSON_MISSING_FIELD, close};
            }
            PyrJsonDiagnostic child = bind_object(data, last[i], fields[i].fields, fields[i].field_count,
                                                  reject_unknown, depth + 1, prepared);
            if (child.status != PYR_JSON_OK) {
                return child;
            }
            continue;
        }
        if (prepared->length == SCALAR_FIELD_LIMIT) {
            return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, close};
        }
        PyrJsonScalar *out = &prepared->storage[prepared->length++];
        if (last[i].end == 0) {
            if (fields[i].fallback.presence == PYR_JSON_ABSENT) {
                return (PyrJsonDiagnostic){PYR_JSON_MISSING_FIELD, close};
            }
            *out = fields[i].fallback;
        } else if (fields[i].kind == PYR_JSON_RECORD_LIST) {
            PyrJsonDiagnostic bound = bind_record_list(data, last[i], &fields[i], reject_unknown, depth + 1);
            if (bound.status != PYR_JSON_OK) {
                return bound;
            }
            *out = (PyrJsonScalar){PYR_JSON_VALUE, pack_range(last[i])};
        } else {
            PyrJsonDiagnostic bound = bind_scalar(data, last[i], &fields[i], out);
            if (bound.status != PYR_JSON_OK) {
                return bound;
            }
        }
    }
    return (PyrJsonDiagnostic){PYR_JSON_OK, range.end};
}

static PyrJsonDiagnostic bind_window(const unsigned char *data, ValueRange range,
                                    const PyrJsonScalarField *fields, size_t field_count,
                                    int reject_unknown, PyrJsonScalar *out, size_t leaf_count) {
    PyrJsonDiagnostic syntax = pyr_json_check_syntax(data + range.start, range.end - range.start);
    if (syntax.status != PYR_JSON_OK) {
        syntax.offset += range.start;
        return syntax;
    }
    PreparedFields prepared = {.length = 0};
    PyrJsonDiagnostic bound = bind_object(data, range, fields, field_count,
                                          reject_unknown, 0, &prepared);
    if (bound.status != PYR_JSON_OK) {
        return bound;
    }
    if (prepared.length != leaf_count) {
        return (PyrJsonDiagnostic){PYR_JSON_SCHEMA_LIMIT, 0};
    }
    if (leaf_count != 0) {
        memcpy(out, prepared.storage, leaf_count * sizeof(*out));
    }
    return bound;
}

PyrJsonDiagnostic pyr_json_bind_scalars(const unsigned char *data, size_t length,
                                       const PyrJsonScalarField *fields, size_t field_count,
                                       int reject_unknown, PyrJsonScalar *out) {
    return bind_window(data, (ValueRange){0, length}, fields, field_count, reject_unknown, out, field_count);
}

static int bind_status(PyrJsonScalar *out, size_t leaf_count, PyrJsonDiagnostic result) {
    enum { INPUT_FORMAT_ERROR = 3, MEMORY_ERROR = 8, VALUE_ERROR = 10 };
    if (result.status == PYR_JSON_OK) {
        return 0;
    }
    if (leaf_count <= SCALAR_FIELD_LIMIT && leaf_count != 0) {
        memset(out, 0, leaf_count * sizeof(*out));
    }
    if (result.status == PYR_JSON_MEMORY) {
        return MEMORY_ERROR;
    }
    return result.status <= PYR_JSON_NUMBER_LIMIT ? INPUT_FORMAT_ERROR : VALUE_ERROR;
}

int pyr_native_json_bind_record(PyrJsonScalar *out, const unsigned char *data, size_t length,
                               const PyrJsonScalarField *fields, size_t field_count, size_t leaf_count) {
    return bind_status(out, leaf_count,
        bind_window(data, (ValueRange){0, length}, fields, field_count, 1, out, leaf_count));
}

int pyr_native_json_bind_window(PyrJsonScalar *out, const unsigned char *data, size_t length,
                                const PyrJsonScalarField *fields, size_t field_count,
                                size_t leaf_count, uint64_t packed) {
    ValueRange range = unpack_range(packed);
    if (range.start >= range.end || range.end > length) {
        return bind_status(out, leaf_count, (PyrJsonDiagnostic){PYR_JSON_MODEL_TYPE, 0});
    }
    return bind_status(out, leaf_count, bind_window(data, range, fields, field_count, 1, out, leaf_count));
}

int pyr_native_json_array_next(int64_t out[2], const unsigned char *data, size_t length,
                               uint64_t packed, size_t previous) {
    enum { VALUE_ERROR = 10 };
    out[0] = out[1] = 0;
    ValueRange range = unpack_range(packed);
    if (range.start >= range.end || range.end > length || data[range.start] != '['
        || (previous != 0 && (previous <= range.start || previous >= range.end))) {
        return VALUE_ERROR;
    }
    Scanner scan = {.data = data, .length = range.end,
                    .cursor = previous == 0 ? range.start + 1 : previous};
    skip_space(&scan);
    if (take(&scan, ']')) {
        return scan.cursor == range.end ? 0 : VALUE_ERROR;
    }
    if (previous != 0 && !take(&scan, ',')) {
        return VALUE_ERROR;
    }
    skip_space(&scan);
    size_t start = scan.cursor;
    if (peek(&scan) != '{' || !scan_value(&scan, 0) || scan.cursor >= range.end) {
        return VALUE_ERROR;
    }
    out[0] = pack_range((ValueRange){start, scan.cursor});
    out[1] = (int64_t)scan.cursor;
    return 0;
}
