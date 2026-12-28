#ifndef PYR_NATIVE_JSON_SYNTAX_H
#define PYR_NATIVE_JSON_SYNTAX_H

#include <stddef.h>
#include <stdint.h>
#include "strdict_support.h"

enum PyrJsonStatus {
    PYR_JSON_OK,
    PYR_JSON_SYNTAX,
    PYR_JSON_UTF8,
    PYR_JSON_DOCUMENT_LIMIT,
    PYR_JSON_DEPTH_LIMIT,
    PYR_JSON_STRING_LIMIT,
    PYR_JSON_NUMBER_LIMIT,
    PYR_JSON_MODEL_TYPE,
    PYR_JSON_MISSING_FIELD,
    PYR_JSON_UNKNOWN_FIELD,
    PYR_JSON_INTEGER_RANGE,
    PYR_JSON_SCHEMA_LIMIT,
    PYR_JSON_OUTPUT_LIMIT,
    PYR_JSON_MEMORY,
    PYR_JSON_FLOAT_RANGE
};

typedef struct {
    enum PyrJsonStatus status;
    size_t offset;
} PyrJsonDiagnostic;

/* The input remains borrowed for the duration of this allocation-free check. */
PyrJsonDiagnostic pyr_json_check_syntax(const unsigned char *data, size_t length);
int64_t pyr_native_json_syntax_offset(const unsigned char *data, size_t length);

enum PyrJsonScalarKind {
    PYR_JSON_I64, PYR_JSON_BOOL, PYR_JSON_RECORD, PYR_JSON_F64, PYR_JSON_STRING, PYR_JSON_RECORD_LIST,
    PYR_JSON_I64_LIST, PYR_JSON_BOOL_LIST
};
enum PyrJsonPresence { PYR_JSON_ABSENT, PYR_JSON_NULL, PYR_JSON_VALUE };

typedef struct {
    enum PyrJsonPresence presence;
    /* F64 holds the binary64 bits. STRING packs the start and end byte offsets. */
    int64_t value;
} PyrJsonScalar;

typedef struct PyrJsonScalarField {
    const unsigned char *name;
    size_t name_length;
    enum PyrJsonScalarKind kind;
    int nullable;
    PyrJsonScalar fallback;
    const struct PyrJsonScalarField *fields;
    size_t field_count;
} PyrJsonScalarField;

/* The compiler supplies trusted, unique schema names and valid exact-type defaults.
 * ABSENT fallback marks a required field. On failure no output slot is modified. */
PyrJsonDiagnostic pyr_json_bind_scalars(const unsigned char *data, size_t length,
                                       const PyrJsonScalarField *fields, size_t field_count,
                                       int reject_unknown, PyrJsonScalar *out);
int pyr_native_json_bind_record(PyrJsonScalar *out, const unsigned char *data, size_t length,
                               const PyrJsonScalarField *fields, size_t field_count, size_t leaf_count);
int pyr_native_json_materialize_string(PyrKeyView *out, const unsigned char *data,
                                       size_t length, uint64_t range, int nullable);
int pyr_native_json_array_next(int64_t out[2], const unsigned char *data, size_t length,
                               uint64_t range, size_t previous);
int pyr_native_json_bind_window(PyrJsonScalar *out, const unsigned char *data, size_t length,
                                const PyrJsonScalarField *fields, size_t field_count,
                                size_t leaf_count, uint64_t range);

#endif
