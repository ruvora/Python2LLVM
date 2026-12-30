#include "pyr_http_v1.h"
#include <signal.h>
#include <stdlib.h>

typedef struct {
    const PyrHttpSpan *path;
    const PyrHttpAppV1 *app;
    uint32_t kind;
    uint32_t prefix;
    uint64_t micros;
} RouteEntry;

enum { BUFFERED, TIMER, STREAM };

extern const PyrHttpAppV1 pyr_http_headers_app, pyr_http_context_app, pyr_http_order_app;
extern const PyrHttpAppV1 pyr_http_stream_app, pyr_http_protected_app;
extern const PyrHttpAppV1 pyr_http_lookups_app, pyr_http_lifetime_app;
extern const PyrHttpSpan pyr_raw_path, pyr_health_path, pyr_context_path, pyr_order_path;
extern const PyrHttpSpan pyr_stream_path, pyr_background_path, pyr_auth_path;
extern const PyrHttpSpan pyr_lookup_path, pyr_dependencies_path, pyr_life_path, pyr_life_error_path;
extern uint64_t pyr_http_timer_micros(void);
extern int pyr_http_stream_initialize(void);
extern void pyr_http_stream_shutdown(void);
extern int pyr_http_lifetime_initialize(void);
extern int pyr_http_lifetime_shutdown(void);
extern int32_t pyr_http_serve_a5_ipv4(const RouteEntry *, size_t, const PyrHttpAppV1 *, uint32_t, uint16_t);

extern int32_t pyr_http_legacy_parse_listen(int, char **, uint32_t *, uint16_t *);

int pyr_http_legacy_ipv4_main(int argc, char **argv) {
    uint32_t ip;
    uint16_t port;
    int32_t parsed = pyr_http_legacy_parse_listen(argc, argv, &ip, &port);
    if (parsed != 0)
        return parsed;
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR || !pyr_http_stream_initialize())
        return 1;
    if (!pyr_http_lifetime_initialize()) {
        pyr_http_stream_shutdown();
        return 1;
    }
    const RouteEntry routes[] = {
        {&pyr_health_path, &pyr_http_context_app, BUFFERED, 0, 0},
        {&pyr_order_path, &pyr_http_order_app, BUFFERED, 1, 0},
        {&pyr_lookup_path, &pyr_http_lookups_app, BUFFERED, 1, 0},
        {&pyr_dependencies_path, &pyr_http_lookups_app, BUFFERED, 0, 0},
        {&pyr_life_path, &pyr_http_lifetime_app, STREAM, 0, 0},
        {&pyr_life_error_path, &pyr_http_lifetime_app, STREAM, 0, 0},
        {&pyr_auth_path, &pyr_http_protected_app, BUFFERED, 0, 0},
        {&pyr_background_path, &pyr_http_stream_app, STREAM, 0, 0},
        {&pyr_stream_path, &pyr_http_stream_app, STREAM, 0, 0},
        {&pyr_context_path, &pyr_http_context_app, TIMER, 0, pyr_http_timer_micros()},
        {&pyr_raw_path, &pyr_http_headers_app, BUFFERED, 0, 0},
    };
    int32_t result = pyr_http_serve_a5_ipv4(routes, sizeof(routes) / sizeof(routes[0]),
                                       &pyr_http_headers_app, ip, port);
    int closed = pyr_http_lifetime_shutdown();
    pyr_http_stream_shutdown();
    return closed && result == PYR_HTTP_OK ? 0 : 1;
}

int main(int argc, char **argv) {
    return pyr_http_legacy_ipv4_main(argc, argv);
}
