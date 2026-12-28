#include "pyr_http_v1.h"
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Static declarations supplied by the compiler's LLVM module. */
typedef struct {
    PyrHttpSpan path;
    PyrHttpSpan condition;
} Route;

extern const Route pyr_a1_routes[];
extern const uint64_t pyr_a1_route_count;
extern const PyrHttpSpan pyr_a1_request_header;
extern const PyrHttpSpan pyr_a1_context_default;
extern int32_t pyr_a1_evaluate(uint64_t route, PyrHttpSpan *context, const PyrHttpSpan *value,
                               const PyrHttpSpan *condition, uint32_t *predicate,
                               int64_t *status, PyrHttpBytes *body, PyrHttpHeader *middleware_header);
extern int32_t pyr_http_serve_a1(const PyrHttpAppV1 *, uint16_t, int64_t);

struct PyrHttpAppFrame {
    PyrHttpFrameState state;
    const PyrHttpHostV1 *host;
    PyrHttpSpan context;
    PyrHttpBytes pending_body;
};

static int trace_enabled;

static int equal(PyrHttpSpan a, PyrHttpSpan b) {
    return a.length == b.length && (!a.length || !memcmp(a.data, b.data, a.length));
}

static PyrHttpSpan span(const char *value) {
    return (PyrHttpSpan){(const uint8_t *)value, strlen(value)};
}

static int32_t evaluate(PyrHttpAppFrame *frame, const PyrHttpRequest *request,
                        PyrHttpStream *stream, uint64_t generation) {
    const PyrHttpHostV1 *host = frame->host;
    PyrHttpRequestView view = {0};
    int32_t status = host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    PyrHttpSpan request_context = span("");
    for (uint64_t i = 0; i < view.header_count; ++i) {
        PyrHttpHeader header = {0};
        status = host->request_header(request, i, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (equal(header.name, pyr_a1_request_header)) {
            request_context = header.value;
            break;
        }
    }

    uint64_t route = pyr_a1_route_count;
    PyrHttpSpan condition = {0};
    uint32_t predicate = 0;
    status = pyr_http_frame_advance(&frame->state, PYR_HTTP_EXECUTING);
    if (status != PYR_HTTP_OK)
        return status;
    for (uint64_t i = 0; i < pyr_a1_route_count; ++i) {
        if (equal(view.path, pyr_a1_routes[i].path)) {
            route = equal(view.method, span("GET")) ? i : pyr_a1_route_count + 1;
            if (route == i)
                condition = pyr_a1_routes[i].condition;
            break;
        }
    }
    int64_t response_status = 0;
    PyrHttpHeader middleware_header = {0};
    status = pyr_a1_evaluate(route, &frame->context, &request_context, &condition, &predicate,
                             &response_status, &frame->pending_body, &middleware_header);
    if (trace_enabled)
        fprintf(stderr, "pyr_http_a1 middleware route=%" PRIu64 " predicate=%u status=%" PRId64 " after=%d restored=%d\n",
                route, predicate, response_status, middleware_header.name.length != 0,
                equal(frame->context, pyr_a1_context_default));
    if (status != PYR_HTTP_OK)
        return status;
    if (response_status < 200 || response_status > 599)
        return PYR_HTTP_INVALID;

    PyrHttpHeader headers[] = {
        {span("content-type"), span("application/json")},
        middleware_header,
        {span("allow"), span("GET")},
    };
    PyrHttpResponseHead head = {headers, response_status == 405 ? 3u : 2u, (uint16_t)response_status};
    status = pyr_http_frame_advance(&frame->state, PYR_HTTP_RESPONSE_READY);
    if (status == PYR_HTTP_OK)
        status = host->publish_head(stream, &head);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_PUBLISHED);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_TRANSMITTING);
    if (status == PYR_HTTP_OK)
        status = host->write_body(stream, generation, &frame->pending_body);
    if (status == PYR_HTTP_OK)
        status = host->finish_body(stream);
    return status;
}

static void drop_frame(PyrHttpAppFrame *frame) {
    if (trace_enabled)
        fprintf(stderr, "pyr_http_a1 cleanup phase=%u pending=%d\n",
                frame->state.phase, frame->pending_body.allocation != NULL);
    frame->host->drop_bytes(&frame->pending_body);
    free(frame);
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out)
        return PYR_HTTP_INVALID;
    *out = NULL;
    if (!host || host->abi_version != PYR_HTTP_ABI_VERSION || host->table_size < sizeof(*host) ||
        !host->request_view || !host->request_header || !host->publish_head || !host->write_body ||
        !host->finish_body || !host->drop_bytes || !generation)
        return PYR_HTTP_INVALID;
    PyrHttpAppFrame *frame = calloc(1, sizeof(*frame));
    if (!frame)
        return PYR_HTTP_NO_MEMORY;
    frame->host = host;
    frame->context = pyr_a1_context_default;
    int32_t status = pyr_http_frame_init(&frame->state, generation);
    if (status == PYR_HTTP_OK)
        status = evaluate(frame, request, stream, generation);
    if (status != PYR_HTTP_OK) {
        drop_frame(frame);
        return status;
    }
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    *out = frame;
    return PYR_HTTP_OK;
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    return event ? pyr_http_frame_event(&frame->state, event->generation) : PYR_HTTP_INVALID;
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    return pyr_http_frame_cancel(&frame->state, generation);
}

int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    char *end = NULL;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (end == argv[1] || *end || port > UINT16_MAX)
        return 2;
    trace_enabled = getenv("PYR_HTTP_A1_TRACE") != NULL;
    static const PyrHttpAppV1 app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};
    return pyr_http_serve_a1(&app, (uint16_t)port, 0) == PYR_HTTP_OK ? 0 : 1;
}
