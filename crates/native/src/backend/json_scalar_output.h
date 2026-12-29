#ifndef PYR_NATIVE_JSON_SCALAR_OUTPUT_H
#define PYR_NATIVE_JSON_SCALAR_OUTPUT_H

#include "bytes_support.h"
#include "json_syntax.h"

PyrJsonDiagnostic pyr_json_write_scalars(PyrBytes *out, const PyrJsonScalarField *fields,
                                        const PyrJsonScalar *values, size_t count);
int pyr_native_json_write_record(PyrBytes *out, const PyrJsonScalarField *fields,
                                const PyrJsonScalar *values, size_t count, size_t leaf_count,
                                const PyrKeyView *strings);
int pyr_native_service_json_write_record(PyrBytes *out, const PyrJsonScalarField *fields,
                                        const PyrJsonScalar *values, size_t count, size_t leaf_count,
                                        const PyrKeyView *strings);

typedef struct PyrJsonLayoutField {
    /* The service support object uses an encoded key prefix in these slots. */
    const unsigned char *name;
    size_t name_length;
    enum PyrJsonScalarKind kind;
    int nullable;
    size_t offset, payload_offset;
    const struct PyrJsonLayoutField *children;
    size_t child_count;
} PyrJsonLayoutField;

typedef void (*PyrJsonDirectString)(PyrKeyView *, const unsigned char *, uint64_t, uint64_t, uint64_t);

int pyr_native_json_write_layout(PyrBytes *out, const void *record, const PyrJsonLayoutField *fields,
                                size_t count, PyrJsonDirectString direct);
int pyr_native_service_json_write_layout(PyrBytes *out, const void *record, const PyrJsonLayoutField *fields,
                                        size_t count, PyrJsonDirectString direct);
int pyr_native_json_write_record_list(PyrBytes *out, const void *list, const PyrJsonLayoutField *fields,
                                     size_t count, PyrJsonDirectString direct);
int pyr_native_json_write_string(PyrBytes *out, const unsigned char *data, uint64_t length,
                                 uint64_t kind, uint64_t auxiliary, PyrJsonDirectString direct);

#endif
