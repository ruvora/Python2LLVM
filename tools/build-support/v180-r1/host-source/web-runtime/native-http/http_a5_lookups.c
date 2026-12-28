#include "pyr_http_v1.h"
#include <signal.h>
#include <stdlib.h>
#include <string.h>

extern const PyrHttpSpan pyr_lookup_path, pyr_dependencies_path;
extern const int64_t pyr_lookup_default, pyr_lookup_minimum;
extern int32_t pyr_lookup_eval(const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_dependencies_eval(PyrHttpBytes *);
extern int32_t pyr_http_a5_lookup_bind(const PyrHttpSpan *, const PyrHttpSpan *, const PyrHttpSpan *,
                                      const PyrHttpSpan *, int64_t, int64_t, PyrHttpBytes *);
extern int32_t pyr_http_serve_a1(const PyrHttpAppV1 *, uint16_t, int64_t);

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan left, PyrHttpSpan right) {
    return left.length == right.length && (!left.length || !memcmp(left.data, right.data, left.length));
}

static int32_t respond(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                       uint16_t status, PyrHttpBytes *body) {
    PyrHttpHeader headers[] = {
        {span("content-type"), span("application/json")},
        {span("x-reference-framework"), span("fastapi")},
        {span("allow"), span("GET")},
    };
    PyrHttpResponseHead head = {headers, status == 405 ? 3u : 2u, status};
    int32_t result = host->publish_head(stream, &head);
    if (result == PYR_HTTP_OK)
        result = host->write_body(stream, generation, body);
    if (result == PYR_HTTP_OK)
        result = host->finish_body(stream);
    host->drop_bytes(body);
    return result;
}

static int32_t lookup(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                      const PyrHttpRequestView *view, PyrHttpBytes *result) {
    PyrHttpSpan item = {view->path.data + pyr_lookup_path.length, view->path.length - pyr_lookup_path.length};
    PyrHttpSpan cookie = {0}, example = {0};
    unsigned seen = 0;
    for (uint64_t index = 0; index < view->header_count && seen != 3; ++index) {
        PyrHttpHeader header = {0};
        int32_t status = host->request_header(request, index, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (!(seen & 1) && equal(header.name, span("cookie"))) {
            cookie = header.value;
            seen |= 1;
        } else if (!(seen & 2) && equal(header.name, span("x-example"))) {
            example = header.value;
            seen |= 2;
        }
    }
    PyrHttpBytes args = {0};
    int32_t status = pyr_http_a5_lookup_bind(&item, &view->query, &cookie, seen & 2 ? &example : NULL,
                                             pyr_lookup_default, pyr_lookup_minimum, &args);
    if (status > 0) {
        *result = args;
        return status;
    }
    if (status != PYR_HTTP_OK)
        return status;
    int32_t fault = pyr_lookup_eval(args.data, args.length, result);
    host->drop_bytes(&args);
    return fault ? PYR_HTTP_IO_ERROR : 200;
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
    int dependencies = equal(view.path, pyr_dependencies_path);
    int has_item = view.path.length > pyr_lookup_path.length &&
        !memcmp(view.path.data, pyr_lookup_path.data, pyr_lookup_path.length) &&
        !memchr(view.path.data + pyr_lookup_path.length, '/', view.path.length - pyr_lookup_path.length);
    int known = dependencies || has_item;
    PyrHttpBytes body = {0};
    if (!known || !equal(view.method, span("GET"))) {
        PyrHttpSpan text = span(known ? "{\"detail\":\"Method Not Allowed\"}" : "{\"detail\":\"Not Found\"}");
        body = (PyrHttpBytes){text.data, text.length, NULL};
        status = known ? 405 : 404;
    } else if (dependencies) {
        status = pyr_dependencies_eval(&body) ? PYR_HTTP_IO_ERROR : 200;
    } else {
        status = lookup(host, request, &view, &body);
    }
    if (status < 0) {
        host->drop_bytes(&body);
        return status;
    }
    return respond(host, stream, generation, (uint16_t)status, &body);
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

const PyrHttpAppV1 pyr_http_lookups_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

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
    return pyr_http_serve_a1(&pyr_http_lookups_app, (uint16_t)port, 0) == PYR_HTTP_OK ? 0 : 1;
}
#endif
