#include "pyr_http_v1.h"
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

extern const PyrHttpSpan pyr_auth_path, pyr_auth_challenges[];
extern const uint16_t pyr_auth_codes[];
extern const uint64_t pyr_auth_count;
extern int64_t pyr_auth_eval(const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_http_a3_check_input(uint32_t, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_serve_a1(const PyrHttpAppV1 *, uint16_t, int64_t);

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan left, PyrHttpSpan right) {
    return left.length == right.length && (!left.length || !memcmp(left.data, right.data, left.length));
}

static int32_t response(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                        uint16_t status, PyrHttpSpan challenge, PyrHttpBytes *body) {
    PyrHttpHeader headers[] = {
        {span("content-type"), span("application/json")},
        {span("x-reference-framework"), span("fastapi")},
        {span("www-authenticate"), challenge},
    };
    if (status == 405)
        headers[2] = (PyrHttpHeader){span("allow"), span("GET")};
    PyrHttpResponseHead head = {headers, challenge.length || status == 405 ? 3u : 2u, status};
    int32_t result = host->publish_head(stream, &head);
    if (result == PYR_HTTP_OK)
        result = host->write_body(stream, generation, body);
    if (result == PYR_HTTP_OK)
        result = host->finish_body(stream);
    host->drop_bytes(body);
    return result;
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out || !host || host->abi_version != PYR_HTTP_ABI_VERSION ||
        host->table_size < sizeof(*host) || !host->request_view || !host->request_header ||
        !host->publish_head || !host->write_body || !host->finish_body || !host->drop_bytes)
        return PYR_HTTP_INVALID;
    *out = NULL;
    PyrHttpRequestView view = {0};
    int32_t status = host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    int route = equal(view.path, pyr_auth_path);
    if (!route || !equal(view.method, span("GET"))) {
        PyrHttpSpan text = span(route ? "{\"detail\":\"Method Not Allowed\"}" : "{\"detail\":\"Not Found\"}");
        PyrHttpBytes body = {text.data, text.length, NULL};
        return response(host, stream, generation, route ? 405 : 404, (PyrHttpSpan){0}, &body);
    }

    PyrHttpSpan credential = {0};
    for (uint64_t index = 0; index < view.header_count; ++index) {
        PyrHttpHeader header = {0};
        status = host->request_header(request, index, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (equal(header.name, span("authorization"))) {
            credential = header.value;
            break;
        }
    }
    const uint8_t *space = credential.length ? memchr(credential.data, ' ', credential.length) : NULL;
    uint64_t scheme = space ? (uint64_t)(space - credential.data) : credential.length;
    if (scheme != 6 || strncasecmp((const char *)credential.data, "Bearer", 6)) {
        PyrHttpSpan text = span("{\"detail\":\"Not authenticated\"}");
        PyrHttpBytes body = {text.data, text.length, NULL};
        return response(host, stream, generation, 401, span("Bearer"), &body);
    }
    PyrHttpSpan token = space ? (PyrHttpSpan){space + 1, credential.length - scheme - 1} : (PyrHttpSpan){0};
    PyrHttpBytes args = {0};
    status = pyr_http_a3_check_input(2, &token, &args);
    if (status != PYR_HTTP_OK)
        return status;
    PyrHttpBytes body = {0};
    int64_t row = pyr_auth_eval(args.data, args.length, &body);
    host->drop_bytes(&args);
    if (row < 0 || (uint64_t)row >= pyr_auth_count) {
        host->drop_bytes(&body);
        return PYR_HTTP_IO_ERROR;
    }
    return response(host, stream, generation, pyr_auth_codes[row], pyr_auth_challenges[row], &body);
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    (void)frame;
    (void)event;
    return PYR_HTTP_INVALID;
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    (void)frame;
    (void)generation;
    return PYR_HTTP_INVALID;
}

static void drop_frame(PyrHttpAppFrame *frame) {
    (void)frame;
}

const PyrHttpAppV1 pyr_http_protected_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

#ifndef PYR_HTTP_COMPONENT
int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    char *end;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (end == argv[1] || *end || port > UINT16_MAX)
        return 2;
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR)
        return 1;
    return pyr_http_serve_a1(&pyr_http_protected_app, (uint16_t)port, 0) == PYR_HTTP_OK ? 0 : 1;
}
#endif
