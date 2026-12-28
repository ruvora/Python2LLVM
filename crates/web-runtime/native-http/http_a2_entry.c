#include "pyr_http_v1.h"
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Resource Resource;
typedef struct AppOwners AppOwners;

typedef struct {
    PyrHttpSpan body;
    int64_t status;
} Reply;

extern int64_t pyr_a2_prepare(Resource **, int64_t mode);
extern int64_t pyr_a2_finish(Resource *, int64_t mode);
extern AppOwners *pyr_a2_open_app(int64_t mode);
extern int64_t pyr_a2_close_app(AppOwners *, int64_t mode);
extern const PyrHttpSpan pyr_a2_path;
extern const Reply pyr_a2_replies[];
extern const uint64_t pyr_a2_reply_count;
extern int32_t pyr_http_serve_a2(const PyrHttpAppV1 *, uint16_t, int64_t);

struct PyrHttpAppFrame {
    PyrHttpFrameState state;
    const PyrHttpHostV1 *host;
    Resource *request;
    int64_t mode;
    PyrHttpBytes body;
};

static PyrHttpSpan span(const char *s) {
    return (PyrHttpSpan){(const uint8_t *)s, strlen(s)};
}

static int equal(PyrHttpSpan a, PyrHttpSpan b) {
    return a.length == b.length && (!a.length || !memcmp(a.data, b.data, a.length));
}

static int32_t close_request(PyrHttpAppFrame *frame) {
    Resource *request = frame->request;
    if (!request)
        return PYR_HTTP_OK;
    frame->request = NULL;
    // The shared verified finally path handles the resource. The transport
    // cancellation or completion reason is separate from its cleanup result.
    return pyr_a2_finish(request, frame->mode) == 0 ? PYR_HTTP_OK : PYR_HTTP_IO_ERROR;
}

static void drop_frame(PyrHttpAppFrame *frame) {
    close_request(frame);
    frame->host->drop_bytes(&frame->body);
    free(frame);
}

static int32_t send_reply(PyrHttpAppFrame *frame, PyrHttpStream *stream, Reply reply) {
    const PyrHttpHostV1 *host = frame->host;
    void *buffer = malloc(reply.body.length);
    if (!buffer)
        return PYR_HTTP_NO_MEMORY;
    memcpy(buffer, reply.body.data, reply.body.length);
    frame->body = (PyrHttpBytes){buffer, reply.body.length, buffer};

    PyrHttpHeader headers[] = {
        {span("content-type"), span("application/json")},
        {span("allow"), span("GET")},
    };
    PyrHttpResponseHead head = {headers, reply.status == 405 ? 2u : 1u, (uint16_t)reply.status};
    int32_t status = pyr_http_frame_advance(&frame->state, PYR_HTTP_RESPONSE_READY);
    if (status == PYR_HTTP_OK)
        status = host->publish_head(stream, &head);
    if (status == PYR_HTTP_OK)
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_PUBLISHED);
    if (status == PYR_HTTP_OK) {
        printf("response:publish:%" PRId64 "\n", reply.status);
        status = pyr_http_frame_advance(&frame->state, PYR_HTTP_TRANSMITTING);
    }
    if (status == PYR_HTTP_OK)
        status = host->write_body(stream, frame->state.generation, &frame->body);
    if (status == PYR_HTTP_OK)
        status = host->finish_body(stream);
    return status;
}

static int32_t evaluate(PyrHttpAppFrame *frame, const PyrHttpRequest *request, PyrHttpStream *stream) {
    PyrHttpRequestView view = {0};
    int32_t status = frame->host->request_view(request, &view);
    if (status != PYR_HTTP_OK)
        return status;
    status = pyr_http_frame_advance(&frame->state, PYR_HTTP_EXECUTING);
    if (status != PYR_HTTP_OK)
        return status;
    if (!equal(view.path, pyr_a2_path))
        return send_reply(frame, stream, (Reply){span("{\"detail\":\"Not Found\"}"), 404});
    if (!equal(view.method, span("GET")))
        return send_reply(frame, stream, (Reply){span("{\"detail\":\"Method Not Allowed\"}"), 405});

    for (uint64_t i = 0; i < view.header_count; ++i) {
        PyrHttpHeader header = {0};
        status = frame->host->request_header(request, i, &header);
        if (status != PYR_HTTP_OK)
            return status;
        if (equal(header.name, span("x-a2-mode"))) {
            if (header.value.length == 1 && header.value.data[0] >= '1' && header.value.data[0] <= '4')
                frame->mode = header.value.data[0] - '0';
            break;
        }
    }

    int64_t row = pyr_a2_prepare(&frame->request, frame->mode);
    if (row < 0 || (uint64_t)row >= pyr_a2_reply_count)
        return PYR_HTTP_IO_ERROR;
    // Row zero is the successful return from the generated try/finally.
    // That edge transfers the request obligation into this suspended frame.
    return send_reply(frame, stream, pyr_a2_replies[row]);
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
    int32_t status = pyr_http_frame_init(&frame->state, generation);
    if (status == PYR_HTTP_OK)
        status = evaluate(frame, request, stream);
    if (status != PYR_HTTP_OK) {
        drop_frame(frame);
        return status;
    }
    *out = frame;
    return frame->request ? PYR_HTTP_WAIT : PYR_HTTP_OK;
}

static int32_t finish(PyrHttpAppFrame *frame) {
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHING);
    int32_t status = close_request(frame);
    pyr_http_frame_advance(&frame->state, PYR_HTTP_FINISHED);
    return status;
}

static int32_t resume(PyrHttpAppFrame *frame, const PyrHttpEvent *event) {
    if (!event || event->kind != PYR_HTTP_BODY_ACCEPTED || event->status != PYR_HTTP_OK)
        return PYR_HTTP_INVALID;
    int32_t status = pyr_http_frame_event(&frame->state, event->generation);
    if (status != PYR_HTTP_OK)
        return status;
    puts("response:body-accepted");
    return finish(frame);
}

static int32_t cancel(PyrHttpAppFrame *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_cancel(&frame->state, generation);
    if (status != PYR_HTTP_OK)
        return status;
    puts("transport:cancelled");
    return finish(frame);
}

static int parse_number(const char *text, unsigned long maximum, unsigned long *value) {
    char *end = NULL;
    *value = strtoul(text, &end, 10);
    return end != text && !*end && *value <= maximum;
}

int main(int argc, char **argv) {
    unsigned long port, mode = 0;
    if ((argc != 2 && argc != 3) || !parse_number(argv[argc - 1], UINT16_MAX, &port) ||
        (argc == 3 && !parse_number(argv[1], 7, &mode)))
        return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    AppOwners *owners = pyr_a2_open_app(mode);
    if (!owners)
        return 1;
    static const PyrHttpAppV1 app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};
    int32_t status = pyr_http_serve_a2(&app, (uint16_t)port, 0);
    int64_t close_status = pyr_a2_close_app(owners, mode);
    return status == PYR_HTTP_OK && close_status == 0 ? 0 : 1;
}
