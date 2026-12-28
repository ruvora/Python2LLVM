#include "pyr_http_v1.h"
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern const PyrHttpSpan pyr_life_path, pyr_life_error_path, pyr_life_error_body;
extern const uint16_t pyr_life_error_status;
extern int32_t pyr_life_open(uint8_t, int64_t *);
extern int32_t pyr_life_stop(uint8_t, int64_t *);
extern int32_t pyr_life_enter(uint8_t, int64_t *);
extern int32_t pyr_life_function_exit(uint8_t, int64_t *);
extern int32_t pyr_life_release(uint8_t, int64_t *);
extern int32_t pyr_life_error(uint8_t, int64_t *);
extern int32_t pyr_life_prepare(int64_t, uint8_t, PyrHttpBytes *);
extern int32_t pyr_http_serve_a4(const PyrHttpAppV1 *, uint16_t);

struct PyrHttpAppFrame {
    PyrHttpFrameState transport;
    int request_held;
};

/* ValueError in the native checked-result ABI. */
enum { PYR_CHECKED_VALUE_ERROR = 10 };

static uint8_t trace;
static int64_t app_generation;

int pyr_http_lifetime_initialize(void) {
    trace = getenv("PYR_HTTP_A5_LIFETIME_TRACE") != NULL || getenv("PYR_HTTP_A4_TRACE") != NULL;
    return pyr_life_open(trace, &app_generation) == 0;
}

int pyr_http_lifetime_shutdown(void) {
    int64_t unused;
    return pyr_life_stop(trace, &unused) == 0;
}

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan left, PyrHttpSpan right) {
    return left.length == right.length && (!left.length || !memcmp(left.data, right.data, left.length));
}

static int32_t release(PyrHttpAppFrame *frame) {
    if (!frame->request_held)
        return PYR_HTTP_OK;
    frame->request_held = 0;
    int64_t unused;
    return pyr_life_release(trace, &unused) == 0 ? PYR_HTTP_OK : PYR_HTTP_IO_ERROR;
}

static void drop_frame(PyrHttpAppFrame *frame) {
    if (frame) {
        release(frame);
        free(frame);
    }
}

static int32_t publish(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint16_t status, uint64_t length) {
    char content_length[32];
    snprintf(content_length, sizeof(content_length), "%llu", (unsigned long long)length);
    PyrHttpHeader headers[] = {
        {span("content-type"), span("application/json")},
        {span("content-length"), span(content_length)},
        {span("x-reference-framework"), span("fastapi")},
        {span("allow"), span("GET")},
    };
    PyrHttpResponseHead head = {headers, status == 405 ? 4u : 3u, status};
    int32_t result = host->publish_head(stream, &head);
    if (result == PYR_HTTP_OK && trace)
        printf("lifetime:head:%u\n", (unsigned)status);
    return result;
}

static int32_t buffered(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                        uint16_t status, PyrHttpSpan text) {
    PyrHttpBytes body = {text.data, text.length, NULL};
    int32_t result = publish(host, stream, status, text.length);
    if (result == PYR_HTTP_OK)
        result = host->write_body(stream, generation, &body);
    if (result == PYR_HTTP_OK)
        result = host->finish_body(stream);
    host->drop_bytes(&body);
    return result;
}

static int32_t start(const PyrHttpHostV1 *host, const PyrHttpRequest *request,
                     PyrHttpStream *stream, uint64_t generation, PyrHttpAppFrame **out) {
    if (!out || !host || host->abi_version != PYR_HTTP_ABI_VERSION || host->table_size < sizeof(*host) ||
        !host->request_view || !host->publish_head || !host->write_body || !host->finish_body || !host->drop_bytes)
        return PYR_HTTP_INVALID;
    *out = NULL;
    PyrHttpRequestView view = {0};
    int32_t status = host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    int error = equal(view.path, pyr_life_error_path);
    if (!error && !equal(view.path, pyr_life_path))
        return buffered(host, stream, generation, 404, span("{\"detail\":\"Not Found\"}"));
    if (!equal(view.method, span("GET")))
        return buffered(host, stream, generation, 405, span("{\"detail\":\"Method Not Allowed\"}"));

    int64_t unused;
    if (error) {
        if (pyr_life_error(trace, &unused) != PYR_CHECKED_VALUE_ERROR)
            return PYR_HTTP_IO_ERROR;
        return buffered(host, stream, generation, pyr_life_error_status, pyr_life_error_body);
    }

    PyrHttpAppFrame *frame = calloc(1, sizeof(*frame));
    if (!frame)
        return PYR_HTTP_NO_MEMORY;
    status = pyr_http_frame_init(&frame->transport, generation);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_EXECUTING);
    PyrHttpBytes body = {0};
    if (status == PYR_HTTP_OK && pyr_life_enter(trace, &unused) == 0) {
        frame->request_held = 1;
        int32_t prepare_fault = pyr_life_prepare(app_generation, trace, &body);
        int32_t cleanup_fault = pyr_life_function_exit(trace, &unused);
        if (prepare_fault || cleanup_fault)
            status = PYR_HTTP_IO_ERROR;
    } else if (status == PYR_HTTP_OK) {
        status = PYR_HTTP_IO_ERROR;
    }
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_RESPONSE_READY);
    if (status == PYR_HTTP_OK)
        status = publish(host, stream, 200, body.length);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_PUBLISHED);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_TRANSMITTING);
    if (status == PYR_HTTP_OK)
        status = host->write_body(stream, generation, &body);
    if (status == PYR_HTTP_OK)
        status = host->finish_body(stream);
    host->drop_bytes(&body);
    if (status != PYR_HTTP_OK) {
        drop_frame(frame);
        return status;
    }
    *out = frame;
    return PYR_HTTP_WAIT;
}

static int32_t finish(PyrHttpAppFrame *frame) {
    int32_t status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_FINISHING);
    int32_t cleaned = release(frame);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->transport, PYR_HTTP_FINISHED);
    return status == PYR_HTTP_OK ? cleaned : status;
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    if (!event || !((event->kind == PYR_HTTP_BODY_ACCEPTED && event->status == PYR_HTTP_OK) ||
                    (event->kind == PYR_HTTP_TRANSPORT_DONE && event->status == PYR_HTTP_CANCELLED)))
        return PYR_HTTP_INVALID;
    int32_t status = pyr_http_frame_event(&frame->transport, event->generation);
    return status == PYR_HTTP_OK ? finish(frame) : status;
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_cancel(&frame->transport, generation);
    return status == PYR_HTTP_OK ? finish(frame) : status;
}

const PyrHttpAppV1 pyr_http_lifetime_app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};

#ifndef PYR_HTTP_COMPONENT
int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    char *end;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (end == argv[1] || *end || port > UINT16_MAX)
        return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR || !pyr_http_lifetime_initialize())
        return 1;
    int32_t status = pyr_http_serve_a4(&pyr_http_lifetime_app, (uint16_t)port);
    return pyr_http_lifetime_shutdown() && status == PYR_HTTP_OK ? 0 : 1;
}
#endif
