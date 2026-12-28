#include "pyr_http_v1.h"
#include <inttypes.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct State State;
extern State *pyr_a4_open(int32_t trace);
extern void pyr_a4_drop(State *);
extern int32_t pyr_a4_chunk(State *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_a4_close(State *);
extern int32_t pyr_a4_reply(PyrHttpBytes *);
extern int32_t pyr_a4_work(State *, uint64_t);
extern int32_t pyr_http_serve_a4(const PyrHttpAppV1 *, uint16_t);
extern const PyrHttpSpan pyr_stream_path, pyr_background_path;
extern const uint64_t pyr_stream_count, pyr_background_count;
extern const uint16_t pyr_background_status;

struct PyrHttpAppFrame {
    PyrHttpFrameState state;
    const PyrHttpHostV1 *host;
    PyrHttpStream *stream;
    uint64_t produced;
    int background;
    int generator_live;
    int final_queued;
};

static State *app_state;
static int trace;

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan left, PyrHttpSpan right) {
    return left.length == right.length && (!left.length || !memcmp(left.data, right.data, left.length));
}

static int32_t close_generator(PyrHttpAppFrame *frame) {
    if (!frame->generator_live)
        return PYR_HTTP_OK;
    frame->generator_live = 0;
    return pyr_a4_close(app_state) ? PYR_HTTP_IO_ERROR : PYR_HTTP_OK;
}

static void drop_frame(PyrHttpAppFrame *frame) {
    close_generator(frame);
    if (trace)
        printf("app:drop:%s\n", frame->background ? "background" : "stream");
    free(frame);
}

static int32_t publish(const PyrHttpHostV1 *host, PyrHttpStream *stream,
                       uint16_t status, const char *type, const char *allow, uint64_t length) {
    char size[24];
    PyrHttpHeader headers[] = {
        {span("content-type"), span(type)},
        {span("x-reference-framework"), span("fastapi")},
        {span("allow"), span(allow ? allow : "")},
    };
    if (length != UINT64_MAX) {
        snprintf(size, sizeof(size), "%" PRIu64, length);
        headers[2] = (PyrHttpHeader){span("content-length"), span(size)};
    }
    PyrHttpResponseHead head = {headers, allow || length != UINT64_MAX ? 3u : 2u, status};
    return host->publish_head(stream, &head);
}

static int32_t write(PyrHttpAppFrame *frame, PyrHttpBytes *bytes) {
    int32_t status = frame->host->write_body(frame->stream, frame->state.generation, bytes);
    frame->host->drop_bytes(bytes);
    return status;
}

static int32_t final_body(PyrHttpAppFrame *frame) {
    int32_t status = frame->host->finish_body(frame->stream);
    if (status == PYR_HTTP_OK) {
        frame->final_queued = 1;
        return PYR_HTTP_WAIT;
    }
    return status;
}

static int32_t produce(PyrHttpAppFrame *frame) {
    if (frame->produced == pyr_stream_count) {
        int32_t closed = close_generator(frame);
        return closed == PYR_HTTP_OK ? final_body(frame) : closed;
    }
    PyrHttpBytes chunk = {0};
    frame->generator_live = 1;
    if (pyr_a4_chunk(app_state, frame->produced, &chunk)) {
        frame->host->drop_bytes(&chunk);
        return PYR_HTTP_NO_MEMORY;
    }
    int32_t status = write(frame, &chunk);
    if (status != PYR_HTTP_OK)
        return status;
    frame->produced++;
    return PYR_HTTP_WAIT;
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
    int streaming = equal(view.path, pyr_stream_path);
    int background = equal(view.path, pyr_background_path);
    const char *method = streaming ? "GET" : "POST";
    if ((!streaming && !background) || !equal(view.method, span(method))) {
        int known = streaming || background;
        PyrHttpSpan body = span(known ? "{\"detail\":\"Method Not Allowed\"}" : "{\"detail\":\"Not Found\"}");
        PyrHttpBytes bytes = {body.data, body.length, NULL};
        status = publish(host, stream, known ? 405 : 404, "application/json", known ? method : NULL, UINT64_MAX);
        if (status == PYR_HTTP_OK)
            status = host->write_body(stream, generation, &bytes);
        if (status == PYR_HTTP_OK)
            status = host->finish_body(stream);
        host->drop_bytes(&bytes);
        return status;
    }
    PyrHttpAppFrame *frame = calloc(1, sizeof(*frame));
    if (!frame)
        return PYR_HTTP_NO_MEMORY;
    frame->host = host;
    frame->stream = stream;
    frame->background = background;
    PyrHttpBytes bytes = {0};
    status = pyr_http_frame_init(&frame->state, generation);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_EXECUTING);
    if (status == PYR_HTTP_OK && background && pyr_a4_reply(&bytes))
        status = PYR_HTTP_NO_MEMORY;
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_RESPONSE_READY);
    if (status == PYR_HTTP_OK)
        status = publish(host, stream, background ? pyr_background_status : 200,
                         background ? "application/json" : "text/plain; charset=utf-8", NULL,
                         background ? bytes.length : UINT64_MAX);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_PUBLISHED);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_TRANSMITTING);
    if (status == PYR_HTTP_OK) {
        if (background) {
            status = write(frame, &bytes);
            if (status == PYR_HTTP_OK)
                status = final_body(frame);
        } else {
            status = produce(frame);
        }
    }
    host->drop_bytes(&bytes);
    if (status != PYR_HTTP_WAIT) {
        drop_frame(frame);
        return status;
    }
    *out = frame;
    return PYR_HTTP_WAIT;
}

static int32_t terminate(PyrHttpAppFrame *frame, int32_t result) {
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    int32_t closed = close_generator(frame);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    return result == PYR_HTTP_OK ? closed : result;
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation);

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    if (!event)
        return PYR_HTTP_INVALID;
    int skipped = event->kind == PYR_HTTP_TRANSPORT_DONE && event->status == PYR_HTTP_CANCELLED;
    if (event->status != PYR_HTTP_OK && !skipped)
        return PYR_HTTP_INVALID;
    int32_t status = pyr_http_frame_event(&frame->state, event->generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (skipped && !frame->background)
        return cancel(frame, event->generation);
    if (!frame->final_queued && event->kind == PYR_HTTP_WRITE_READY) {
        status = produce(frame);
        return status == PYR_HTTP_WAIT ? status : terminate(frame, status);
    }
    if (!frame->final_queued || (!skipped && event->kind != PYR_HTTP_BODY_ACCEPTED))
        return PYR_HTTP_INVALID;
    if (skipped && trace)
        puts("wire:final-skipped");
    if (frame->background) {
        for (uint64_t index = 0; index < pyr_background_count; index++) {
            if (pyr_a4_work(app_state, index)) {
                if (trace)
                    puts("app:background-error");
                return terminate(frame, PYR_HTTP_IO_ERROR);
            }
        }
    }
    return terminate(frame, PYR_HTTP_OK);
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_cancel(&frame->state, generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (trace)
        printf("app:cancel:%s\n", frame->background ? "background" : "stream");
    return terminate(frame, PYR_HTTP_OK);
}

const PyrHttpAppV1 pyr_http_stream_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

int pyr_http_stream_initialize(void) {
    trace = getenv("PYR_HTTP_A4_TRACE") != NULL;
    setvbuf(stdout, NULL, _IOLBF, 0);
    app_state = pyr_a4_open(trace);
    return app_state != NULL;
}

void pyr_http_stream_shutdown(void) {
    pyr_a4_drop(app_state);
    app_state = NULL;
#ifndef PYR_HTTP_COMPONENT
    if (trace)
        puts("app:shutdown");
#endif
}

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
    if (!pyr_http_stream_initialize())
        return 1;
    int32_t status = pyr_http_serve_a4(&pyr_http_stream_app, (uint16_t)port);
    pyr_http_stream_shutdown();
    return status == PYR_HTTP_OK ? 0 : 1;
}
#endif
