#include "pyr_http_v1.h"
#include <signal.h>
#include <stdlib.h>
#include <string.h>

extern const PyrHttpSpan pyr_raw_path;
extern const PyrHttpHeader pyr_raw_headers[];
extern const uint64_t pyr_raw_count;
extern int32_t pyr_raw_body(PyrHttpBytes *);
extern int32_t pyr_http_serve_a1(const PyrHttpAppV1 *, uint16_t, int64_t);

#ifdef PYR_HTTP_COMPONENT
extern const PyrHttpSpan pyr_a7a_unsupported[];
extern const uint64_t pyr_a7a_unsupported_count;
#endif

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan left, PyrHttpSpan right) {
    return left.length == right.length && (!left.length || !memcmp(left.data, right.data, left.length));
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out || !host || host->abi_version != PYR_HTTP_ABI_VERSION ||
        host->table_size < sizeof(*host) || !host->request_view ||
        !host->publish_head || !host->write_body || !host->finish_body || !host->drop_bytes)
        return PYR_HTTP_INVALID;
    *out = NULL;
    PyrHttpRequestView view = {0};
    int32_t status = host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    PyrHttpBytes bytes = {0};
    PyrHttpHeader fallback[] = {
        {span("content-type"), span("application/json")},
        {span("x-reference-framework"), span("fastapi")},
        {span("allow"), span("GET")},
    };
    PyrHttpHeader internal = {span("content-type"), span("text/plain; charset=utf-8")};
    PyrHttpResponseHead head = {pyr_raw_headers, pyr_raw_count, 200};
    if (!equal(view.path, pyr_raw_path) || !equal(view.method, span("GET"))) {
        int known = equal(view.path, pyr_raw_path);
        int unsupported = 0;
#ifdef PYR_HTTP_COMPONENT
        for (uint64_t i = 0; i < pyr_a7a_unsupported_count; ++i)
            unsupported |= equal(view.path, pyr_a7a_unsupported[i]);
#endif
        const char *detail = known ? "{\"detail\":\"Method Not Allowed\"}" : "{\"detail\":\"Not Found\"}";
        if (unsupported)
            detail = "{\"detail\":\"Unsupported in Native profile\"}";
        PyrHttpSpan body = span(detail);
        bytes = (PyrHttpBytes){body.data, body.length, NULL};
        head = (PyrHttpResponseHead){fallback, known ? 3u : 2u, unsupported ? 501 : known ? 405 : 404};
    } else if (pyr_raw_body(&bytes)) {
        host->drop_bytes(&bytes);
        PyrHttpSpan body = span("Internal Server Error");
        bytes = (PyrHttpBytes){body.data, body.length, NULL};
        head = (PyrHttpResponseHead){&internal, 1, 500};
    }
    status = host->publish_head(stream, &head);
    if (status == PYR_HTTP_OK)
        status = host->write_body(stream, generation, &bytes);
    if (status == PYR_HTTP_OK)
        status = host->finish_body(stream);
    host->drop_bytes(&bytes);
    return status;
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

const PyrHttpAppV1 pyr_http_headers_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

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
    return pyr_http_serve_a1(&pyr_http_headers_app, (uint16_t)port, 0) == PYR_HTTP_OK ? 0 : 1;
}
#endif
