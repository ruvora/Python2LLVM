#ifndef PYR_HTTP_JSON_PROFILE_H
#define PYR_HTTP_JSON_PROFILE_H

#include "pyr_http_v1.h"
#include <string.h>
#include <strings.h>

/* The bounded a3 wire agreement covers an absent content type or one JSON
 * content type. Other body decoders need a distinct preflight decision. */
static int32_t pyr_http_json_preflight(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                                      uint64_t header_count) {
    static const char name[] = "content-type";
    static const char value[] = "application/json";
    unsigned matches = 0;
    for (uint64_t index = 0; index < header_count; ++index) {
        PyrHttpHeader header = {0};
        int32_t status = host->request_header(request, index, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (header.name.length != sizeof(name) - 1 || memcmp(header.name.data, name, sizeof(name) - 1))
            continue;
        if (++matches != 1 || header.value.length != sizeof(value) - 1 ||
            strncasecmp((const char *)header.value.data, value, sizeof(value) - 1))
            return 501;
    }
    return PYR_HTTP_OK;
}

#endif
