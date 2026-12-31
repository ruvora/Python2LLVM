#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Matches the owned UTF-8 string carrier used by generated Native code. */
typedef struct {
    const unsigned char *data;
    uint64_t scalars, kind, bytes;
    void *owner;
} EnvironmentText;

_Static_assert(sizeof(EnvironmentText) == 40 && offsetof(EnvironmentText, owner) == 32,
               "unexpected startup string layout");

enum { INTEGER_RANGE = 1, MEMORY_ERROR = 8, VALUE_ERROR = 10, UTF8 = 16 };

static const unsigned char *environment_value(const char *key, const unsigned char *fallback,
                                               size_t *length) {
    const char *value = getenv(key);
    if (!value) return fallback;
    *length = strlen(value);
    return (const unsigned char *)value;
}

static int utf8_scalars(const unsigned char *text, size_t bytes, uint64_t *count) {
    size_t cursor = 0;
    *count = 0;
    while (cursor < bytes) {
        unsigned char first = text[cursor++];
        if (first >= 0x80) {
            size_t tails;
            if (first >= 0xc2 && first <= 0xdf) tails = 1;
            else if (first >= 0xe0 && first <= 0xef) tails = 2;
            else if (first >= 0xf0 && first <= 0xf4) tails = 3;
            else return VALUE_ERROR;
            if (tails > bytes - cursor) return VALUE_ERROR;
            unsigned char second = text[cursor];
            if ((first == 0xe0 && second < 0xa0) || (first == 0xed && second >= 0xa0)
                || (first == 0xf0 && second < 0x90) || (first == 0xf4 && second >= 0x90))
                return VALUE_ERROR;
            for (size_t index = 0; index < tails; ++index) {
                if ((text[cursor++] & 0xc0) != 0x80) return VALUE_ERROR;
            }
        }
        ++*count;
    }
    return 0;
}

int pyr_service_environment_text(EnvironmentText *out, const char *key,
                                 const unsigned char *fallback, size_t length, int required) {
    static const unsigned char empty[] = {0};
    *out = (EnvironmentText){0};
    const unsigned char *text = environment_value(key, fallback, &length);
    if (!text) return required ? VALUE_ERROR : 0;
    uint64_t scalars;
    int status = utf8_scalars(text, length, &scalars);
    if (status) return status;
    if (length == 0) {
        *out = (EnvironmentText){empty, 0, UTF8, 0, NULL};
        return 0;
    }
    unsigned char *copy = malloc(length);
    if (!copy) return MEMORY_ERROR;
    memcpy(copy, text, length);
    *out = (EnvironmentText){copy, scalars, UTF8, length, copy};
    return 0;
}

static int space(unsigned char byte) {
    return byte == ' ' || (byte >= '\t' && byte <= '\r');
}

static int integer(const unsigned char *text, size_t length, int64_t *out) {
    size_t start = 0;
    while (start < length && space(text[start])) ++start;
    while (length > start && space(text[length - 1])) --length;
    if (length == start) return VALUE_ERROR;

    int negative = text[start] == '-';
    if (negative || text[start] == '+') ++start;
    uint64_t limit = (uint64_t)INT64_MAX + negative;
    uint64_t value = 0;
    int digit_seen = 0;
    for (; start < length; ++start) {
        unsigned char byte = text[start];
        if (byte == '_' && digit_seen) {
            digit_seen = 0;
            continue;
        }
        if (byte < '0' || byte > '9') return VALUE_ERROR;
        uint64_t digit = byte - '0';
        if (value > (limit - digit) / 10) return INTEGER_RANGE;
        value = value * 10 + digit;
        digit_seen = 1;
    }
    if (!digit_seen) return VALUE_ERROR;
    *out = negative ? (value == limit ? INT64_MIN : -(int64_t)value) : (int64_t)value;
    return 0;
}

int pyr_service_environment_scalar(int64_t *out, const char *key,
                                   const unsigned char *fallback, size_t length,
                                   int required, int truth) {
    *out = 0;
    const unsigned char *text = environment_value(key, fallback, &length);
    if (truth && (text || !required)) {
        *out = text && length != 0;
        return 0;
    }
    return text ? integer(text, length, out) : VALUE_ERROR;
}
