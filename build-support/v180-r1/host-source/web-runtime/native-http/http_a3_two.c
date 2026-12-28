#include "pyr_http_v1.h"
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern uint64_t pyr_http_timer_micros(void);
extern int32_t pyr_http_timer_save(PyrHttpBytes *, const uint8_t *, uint64_t);
extern void pyr_http_timer_take(PyrHttpBytes *, PyrHttpBytes *);
extern int32_t pyr_http_timer_join(PyrHttpBytes *, const uint8_t *, uint64_t, const uint8_t *, uint64_t);
extern int32_t pyr_http_a3_pair_input(uint32_t, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_a3_context_reply(const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_http_serve_a3_two_timers(const PyrHttpAppV1 *, uint16_t, uint64_t);
extern const PyrHttpSpan pyr_context_path, pyr_health_path, pyr_health_reply;
extern const PyrHttpSpan pyr_first_header, pyr_second_header;

struct PyrHttpAppFrame {
    PyrHttpFrameState state;
    const PyrHttpHostV1 *host;
    PyrHttpStream *stream;
    unsigned stage;
    PyrHttpBytes staged_right;
    PyrHttpBytes child;
    PyrHttpBytes first;
};

static int trace;

static PyrHttpSpan span(const char *text) {
    return (PyrHttpSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(PyrHttpSpan a, PyrHttpSpan b) {
    return a.length == b.length && (!a.length || !memcmp(a.data, b.data, a.length));
}

static void cleanup(PyrHttpAppFrame *frame) {
    frame->host->drop_bytes(&frame->child);
    frame->host->drop_bytes(&frame->first);
    frame->host->drop_bytes(&frame->staged_right);
}

static void drop_frame(PyrHttpAppFrame *frame) {
    cleanup(frame);
    if (trace)
        printf("two:drop:%u\n", frame->stage);
    free(frame);
}

static int32_t send(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                    uint16_t status, PyrHttpBytes *body) {
    PyrHttpHeader header = {span("content-type"), span("application/json")};
    PyrHttpResponseHead head = {&header, 1, status};
    int32_t code = host->publish_head(stream, &head);
    if (code == PYR_HTTP_OK)
        code = host->write_body(stream, generation, body);
    if (code == PYR_HTTP_OK)
        code = host->finish_body(stream);
    host->drop_bytes(body);
    return code;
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
    if (!equal(view.method, span("GET")) || !equal(view.path, pyr_context_path)) {
        int health = equal(view.method, span("GET")) && equal(view.path, pyr_health_path);
        PyrHttpSpan body = health ? pyr_health_reply : span("{\"detail\":\"Not Found\"}");
        PyrHttpBytes bytes = {body.data, body.length, NULL};
        return send(host, stream, generation, health ? 200 : 404, &bytes);
    }
    PyrHttpSpan tokens[2] = {{0}, {0}};
    unsigned set = 0;
    for (uint64_t index = 0; index < view.header_count && set != 3; index++) {
        PyrHttpHeader header = {0};
        status = host->request_header(request, index, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (!(set & 1) && equal(header.name, pyr_first_header)) {
            tokens[0] = header.value;
            set |= 1;
        }
        if (!(set & 2) && equal(header.name, pyr_second_header)) {
            tokens[1] = header.value;
            set |= 2;
        }
    }
    PyrHttpAppFrame *frame = calloc(1, sizeof(*frame));
    if (!frame)
        return PYR_HTTP_NO_MEMORY;
    frame->host = host;
    frame->stream = stream;
    frame->stage = 1;
    status = pyr_http_frame_init(&frame->state, generation);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_EXECUTING);
    PyrHttpBytes left = {0};
    if (status == PYR_HTTP_OK)
        status = pyr_http_a3_pair_input(0, &tokens[0], &left);
    if (status == PYR_HTTP_OK)
        status = pyr_http_a3_pair_input(1, &tokens[1], &frame->staged_right);
    if (status == PYR_HTTP_OK && pyr_http_timer_save(&frame->child, left.data, left.length))
        status = PYR_HTTP_NO_MEMORY;
    host->drop_bytes(&left);
    if (status != PYR_HTTP_OK) {
        drop_frame(frame);
        return status;
    }
    if (trace)
        puts("two:wait:1");
    *out = frame;
    return PYR_HTTP_WAIT;
}

static int32_t finish(PyrHttpAppFrame *frame, int32_t status) {
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    cleanup(frame);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    return status;
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    if (!event || event->kind != (frame->stage == 1 ? PYR_HTTP_TIMER_READY : PYR_HTTP_SECOND_TIMER_READY))
        return PYR_HTTP_STALE;
    int32_t status = pyr_http_frame_event(&frame->state, event->generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (event->status != PYR_HTTP_OK) {
        if (trace)
            printf("two:failure:%u\n", frame->stage);
        return finish(frame, PYR_HTTP_IO_ERROR);
    }
    if (trace)
        printf("two:resume:%u\n", frame->stage);
    if (frame->stage == 1) {
        pyr_http_timer_take(&frame->child, &frame->first);
        frame->stage = 2;
        int32_t fault = pyr_http_timer_save(&frame->child, frame->staged_right.data, frame->staged_right.length);
        frame->host->drop_bytes(&frame->staged_right);
        if (fault)
            return finish(frame, PYR_HTTP_NO_MEMORY);
        if (trace)
            puts("two:wait:2");
        return PYR_HTTP_WAIT;
    }
    PyrHttpBytes second = {0}, combined = {0}, response = {0};
    pyr_http_timer_take(&frame->child, &second);
    int32_t fault = pyr_http_timer_join(&combined, frame->first.data, frame->first.length, second.data, second.length);
    frame->host->drop_bytes(&second);
    if (!fault)
        fault = pyr_http_a3_context_reply(combined.data, combined.length, &response);
    frame->host->drop_bytes(&combined);
    if (fault) {
        frame->host->drop_bytes(&response);
        return finish(frame, PYR_HTTP_IO_ERROR);
    }
    pyr_http_frame_advance(&frame->state, PYR_HTTP_RESPONSE_READY);
    return finish(frame, send(frame->host, frame->stream, event->generation, 200, &response));
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_cancel(&frame->state, generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (trace)
        printf("two:cancel:%u\n", frame->stage);
    return finish(frame, PYR_HTTP_OK);
}

int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    char *end;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (end == argv[1] || *end || port > UINT16_MAX)
        return 2;
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR)
        return 1;
    trace = getenv("PYR_HTTP_A3_TRACE") != NULL;
    setvbuf(stdout, NULL, _IOLBF, 0);
    static const PyrHttpAppV1 app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};
    return pyr_http_serve_a3_two_timers(&app, (uint16_t)port, pyr_http_timer_micros()) == PYR_HTTP_OK ? 0 : 1;
}
