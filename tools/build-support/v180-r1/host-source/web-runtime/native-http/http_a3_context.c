#include "pyr_http_v1.h"
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern uint64_t pyr_http_timer_micros(void);
extern int32_t pyr_http_timer_save(PyrHttpBytes *, const uint8_t *, uint64_t);
extern void pyr_http_timer_take(PyrHttpBytes *, PyrHttpBytes *);
extern int32_t pyr_http_a3_context_reply(const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_http_a3_check_input(uint32_t, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_serve_a3_timer(const PyrHttpAppV1 *, uint16_t, uint64_t);
extern const PyrHttpSpan pyr_context_path, pyr_health_path, pyr_health_reply;

struct PyrHttpAppFrame {
    PyrHttpFrameState state;
    const PyrHttpHostV1 *host;
    PyrHttpStream *stream;
    PyrHttpBytes local;
};

static int trace;

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan a, PyrHttpSpan b) {
    return a.length == b.length && (!a.length || !memcmp(a.data, b.data, a.length));
}

static void drop_frame(PyrHttpAppFrame *frame) {
    frame->host->drop_bytes(&frame->local);
    free(frame);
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

static int32_t literal(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                       uint16_t status, PyrHttpSpan body) {
    PyrHttpBytes bytes = {body.data, body.length, NULL};
    return respond(host, stream, generation, status, &bytes);
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out || !host || host->abi_version != PYR_HTTP_ABI_VERSION ||
        host->table_size < sizeof(*host) || !host->request_view || !host->request_header ||
        !host->publish_head || !host->write_body || !host->finish_body || !host->drop_bytes)
        return PYR_HTTP_INVALID;
    *out = NULL;
    PyrHttpRequestView request_view = {0};
    int32_t status = host->request_view(request, &request_view);
    if (status != PYR_HTTP_OK)
        return status;
    int context = equal(request_view.path, pyr_context_path);
    if (!context && !equal(request_view.path, pyr_health_path))
        return literal(host, stream, generation, 404, span("{\"detail\":\"Not Found\"}"));
    if (!equal(request_view.method, span("GET")))
        return literal(host, stream, generation, 405, span("{\"detail\":\"Method Not Allowed\"}"));
    if (!context)
        return literal(host, stream, generation, 200, pyr_health_reply);
    PyrHttpSpan token = {0};
    for (uint64_t i = 0; i < request_view.header_count; i++) {
        PyrHttpHeader header = {0};
        status = host->request_header(request, i, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (equal(header.name, span("x-request-id"))) {
            token = header.value;
            break;
        }
    }
    PyrHttpAppFrame *frame = calloc(1, sizeof(*frame));
    if (!frame)
        return PYR_HTTP_NO_MEMORY;
    frame->host = host;
    frame->stream = stream;
    status = pyr_http_frame_init(&frame->state, generation);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_EXECUTING);
    PyrHttpBytes input = {0};
    if (status == PYR_HTTP_OK)
        status = pyr_http_a3_check_input(2, &token, &input);
    if (status == PYR_HTTP_OK)
        status = pyr_http_timer_save(&frame->local, input.data, input.length) == 0 ? PYR_HTTP_OK : PYR_HTTP_NO_MEMORY;
    host->drop_bytes(&input);
    if (status != PYR_HTTP_OK) {
        drop_frame(frame);
        return status;
    }
    if (trace)
        puts("a3-timer:wait");
    *out = frame;
    return PYR_HTTP_WAIT;
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    if (!event || event->kind != PYR_HTTP_TIMER_READY || event->status != PYR_HTTP_OK)
        return PYR_HTTP_INVALID;
    int32_t status = pyr_http_frame_event(&frame->state, event->generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (trace)
        puts("a3-timer:resume");
    PyrHttpBytes saved = {0}, body = {0};
    pyr_http_timer_take(&frame->local, &saved);
    int32_t fault = pyr_http_a3_context_reply(saved.data, saved.length, &body);
    frame->host->drop_bytes(&saved);
    if (fault) {
        frame->host->drop_bytes(&body);
        return PYR_HTTP_IO_ERROR;
    }
    pyr_http_frame_advance(&frame->state, PYR_HTTP_RESPONSE_READY);
    status = respond(frame->host, frame->stream, event->generation, 200, &body);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    return status;
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_cancel(&frame->state, generation);
    if (status != PYR_HTTP_OK)
        return status;
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    frame->host->drop_bytes(&frame->local);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    if (trace)
        puts("a3-timer:cancel");
    return PYR_HTTP_OK;
}

const PyrHttpAppV1 pyr_http_context_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

#ifndef PYR_HTTP_COMPONENT
int main(int argc, char **argv) {
    char *end;
    if (argc != 2)
        return 2;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (end == argv[1] || *end || port > UINT16_MAX)
        return 2;
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR)
        return 1;
    trace = getenv("PYR_HTTP_A3_TRACE") != NULL;
    setvbuf(stdout, NULL, _IOLBF, 0);
    return pyr_http_serve_a3_timer(&pyr_http_context_app, (uint16_t)port, pyr_http_timer_micros()) == PYR_HTTP_OK ? 0 : 1;
}
#endif
