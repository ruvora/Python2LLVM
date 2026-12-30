#include "pyr_http_v1.h"
#include "pyr_http_json_profile.h"
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Inventory Inventory;
extern Inventory *pyr_a3_open(void);
extern void pyr_a3_close(Inventory *);
extern int32_t pyr_a3_query(Inventory *, const uint8_t *, uint64_t, PyrHttpBytes *);
extern int32_t pyr_a3_reserve(Inventory *, const uint8_t *, uint64_t, PyrHttpBytes *);
extern const PyrHttpSpan pyr_a3_stock_path, pyr_a3_post_path, pyr_a3_query_error, pyr_a3_reserve_error;
extern const uint16_t pyr_a3_query_status, pyr_a3_reserve_status;
extern int32_t pyr_http_a3_check_input(uint32_t, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_a3_project(uint32_t, const PyrHttpSpan *, PyrHttpBytes *);
extern int32_t pyr_http_serve_a1_ipv4(const PyrHttpAppV1 *, uint32_t, uint16_t, int64_t);

/* The single local HTTP executor has exclusive access to this inventory.
 * A guest callback runs to completion before the executor polls another one. */
static Inventory *inventory;

static PyrHttpSpan span(const char *s) {
    return (PyrHttpSpan){(const uint8_t *)s, strlen(s)};
}

static int equal(PyrHttpSpan a, PyrHttpSpan b) {
    return a.length == b.length && (!a.length || !memcmp(a.data, b.data, a.length));
}

static int32_t response(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                        uint16_t status, const char *allow, PyrHttpBytes *body) {
    PyrHttpHeader headers[2] = {
        {span("content-type"), span("application/json")},
        {span("allow"), span(allow ? allow : "")},
    };
    PyrHttpResponseHead head = {headers, allow ? 2u : 1u, status};
    int32_t result = host->publish_head(stream, &head);
    if (result == PYR_HTTP_OK)
        result = host->write_body(stream, generation, body);
    if (result == PYR_HTTP_OK)
        result = host->finish_body(stream);
    host->drop_bytes(body);
    return result;
}

static int32_t borrowed_reply(const PyrHttpHostV1 *host, PyrHttpStream *stream, uint64_t generation,
                             uint16_t status, const char *allow, PyrHttpSpan body) {
    PyrHttpBytes bytes = {body.data, body.length, NULL};
    return response(host, stream, generation, status, allow, &bytes);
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
    PyrHttpSpan input = {0};
    PyrHttpBytes body = {0};
    uint32_t kind;
    if (equal(view.path, pyr_a3_post_path)) {
        kind = 1;
        if (!equal(view.method, span("POST")))
            return borrowed_reply(host, stream, generation, 405, "POST", span("{\"detail\":\"Method Not Allowed\"}"));
        status = pyr_http_json_preflight(host, request, view.header_count);
        if (status == 501)
            return borrowed_reply(host, stream, generation, 501, NULL,
                                  span("{\"detail\":\"Outside the verified reservation content types\"}"));
        if (status != PYR_HTTP_OK)
            return status;
        status = host->read_body(stream, generation, UINT64_MAX, &body);
        if (status != PYR_HTTP_OK && status != PYR_HTTP_END)
            return status;
        input = (PyrHttpSpan){body.data, body.length};
    } else if (view.path.length > pyr_a3_stock_path.length &&
               !memcmp(view.path.data, pyr_a3_stock_path.data, pyr_a3_stock_path.length)) {
        kind = 0;
        input = (PyrHttpSpan){view.path.data + pyr_a3_stock_path.length, view.path.length - pyr_a3_stock_path.length};
        if (!equal(view.method, span("GET")))
            return borrowed_reply(host, stream, generation, 405, "GET", span("{\"detail\":\"Method Not Allowed\"}"));
    } else {
        return borrowed_reply(host, stream, generation, 404, NULL, span("{\"detail\":\"Not Found\"}"));
    }
    PyrHttpBytes checked = {0};
    status = pyr_http_a3_check_input(kind, &input, &checked);
    host->drop_bytes(&body);
    if (status < 0)
        return status;
    if (status != PYR_HTTP_OK)
        return response(host, stream, generation, (uint16_t)status, NULL, &checked);

    PyrHttpBytes produced = {0};
    int32_t fault = kind ? pyr_a3_reserve(inventory, checked.data, checked.length, &produced)
                         : pyr_a3_query(inventory, checked.data, checked.length, &produced);
    host->drop_bytes(&checked);
    if (fault) {
        host->drop_bytes(&produced);
        /* These are the typed faults emitted by the verified endpoint. The
         * source declarations supply the HTTP codes and the payloads. */
        if (kind == 0 && fault == 5)
            return borrowed_reply(host, stream, generation, pyr_a3_query_status, NULL, pyr_a3_query_error);
        if (kind == 1 && fault == 10)
            return borrowed_reply(host, stream, generation, pyr_a3_reserve_status, NULL, pyr_a3_reserve_error);
        return PYR_HTTP_IO_ERROR;
    }
    PyrHttpSpan raw = {produced.data, produced.length};
    PyrHttpBytes projected = {0};
    status = pyr_http_a3_project(kind, &raw, &projected);
    host->drop_bytes(&produced);
    if (status != PYR_HTTP_OK)
        return status;
    return response(host, stream, generation, kind ? 201 : 200, NULL, &projected);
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

extern int32_t pyr_http_legacy_parse_listen(int, char **, uint32_t *, uint16_t *);

int pyr_http_legacy_ipv4_main(int argc, char **argv) {
    uint32_t ip;
    uint16_t port;
    int32_t parsed = pyr_http_legacy_parse_listen(argc, argv, &ip, &port);
    if (parsed != 0)
        return parsed;
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR)
        return 1;
    inventory = pyr_a3_open();
    if (!inventory)
        return 1;
    static const PyrHttpAppV1 app = {PYR_HTTP_ABI_VERSION, sizeof(PyrHttpAppV1), start, resume, cancel, drop_frame};
    int32_t status = pyr_http_serve_a1_ipv4(&app, ip, port, 0);
    pyr_a3_close(inventory);
    return status == PYR_HTTP_OK ? 0 : 1;
}

int main(int argc, char **argv) {
    return pyr_http_legacy_ipv4_main(argc, argv);
}
