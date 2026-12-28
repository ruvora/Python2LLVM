#include "pyr_http_v1.h"
#include "pyr_http_json_profile.h"
#include <signal.h>
#include <stdlib.h>
#include <string.h>

extern const PyrHttpSpan pyr_order_path;
typedef struct {
    PyrHttpSpan name;
    uint32_t kind;
} ProjectionField;
extern const ProjectionField pyr_order_projection[];
extern const uint64_t pyr_order_projection_count;
extern int32_t pyr_order_eval(const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_http_a3_order_bind(const PyrHttpSpan *, const PyrHttpSpan *, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_project_json(const PyrHttpSpan *, const ProjectionField *, uint64_t, PyrHttpBytes *);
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
        {span("allow"), span("POST")},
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

static int32_t literal(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                       uint16_t status, PyrHttpSpan text) {
    PyrHttpBytes bytes = {text.data, text.length, NULL};
    return respond(host, stream, generation, status, &bytes);
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out || !host || host->abi_version != PYR_HTTP_ABI_VERSION ||
        host->table_size < sizeof(*host) || !host->request_view || !host->request_header || !host->read_body ||
        !host->publish_head || !host->write_body || !host->finish_body || !host->drop_bytes)
        return PYR_HTTP_INVALID;
    *out = NULL;
    PyrHttpRequestView view = {0};
    int32_t status = host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    if (view.path.length <= pyr_order_path.length ||
        memcmp(view.path.data, pyr_order_path.data, pyr_order_path.length))
        return literal(host, stream, generation, 404, span("{\"detail\":\"Not Found\"}"));
    PyrHttpSpan path = {view.path.data + pyr_order_path.length, view.path.length - pyr_order_path.length};
    if (memchr(path.data, '/', path.length))
        return literal(host, stream, generation, 404, span("{\"detail\":\"Not Found\"}"));
    if (!equal(view.method, span("POST")))
        return literal(host, stream, generation, 405, span("{\"detail\":\"Method Not Allowed\"}"));
    status = pyr_http_json_preflight(host, request, view.header_count);
    if (status == 501)
        return literal(host, stream, generation, 501, span("{\"detail\":\"Outside the verified order content types\"}"));
    if (status != PYR_HTTP_OK)
        return status;
    PyrHttpBytes body = {0};
    status = host->read_body(stream, generation, UINT64_MAX, &body);
    if (status != PYR_HTTP_OK && status != PYR_HTTP_END)
        return status;
    PyrHttpSpan received = {body.data, body.length};
    PyrHttpBytes args = {0};
    status = pyr_http_a3_order_bind(&path, &view.query, &received, &args);
    host->drop_bytes(&body);
    if (status < 0)
        return status;
    if (status != PYR_HTTP_OK)
        return respond(host, stream, generation, (uint16_t)status, &args);
    PyrHttpBytes raw = {0};
    int32_t fault = pyr_order_eval(args.data, args.length, &raw);
    host->drop_bytes(&args);
    if (fault) {
        host->drop_bytes(&raw);
        return PYR_HTTP_IO_ERROR;
    }
    PyrHttpSpan result = {raw.data, raw.length};
    PyrHttpBytes projected = {0};
    status = pyr_http_project_json(&result, pyr_order_projection, pyr_order_projection_count, &projected);
    host->drop_bytes(&raw);
    return status == PYR_HTTP_OK ? respond(host, stream, generation, 200, &projected) : status;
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

const PyrHttpAppV1 pyr_http_order_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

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
    return pyr_http_serve_a1(&pyr_http_order_app, (uint16_t)port, 0) == PYR_HTTP_OK ? 0 : 1;
}
#endif
