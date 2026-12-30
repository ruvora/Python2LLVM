/* Drive compiled route callbacks at exact suspension sites under sanitizers. */
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    uint64_t number, length;
    const uint8_t *data;
    uint64_t present;
} Input;

typedef struct {
    uint64_t value, calls, exception_site;
    struct { void *data; uint64_t length, capacity; } body;
} Output;

typedef struct {
    Output output;
    void *continuation;
    int status;
    uint8_t cancelled;
} Coroutine;

_Static_assert(offsetof(Coroutine, output) == 0, "output ABI");
_Static_assert(offsetof(Coroutine, continuation) == 48, "continuation ABI");
_Static_assert(offsetof(Coroutine, status) == 56, "status ABI");
_Static_assert(offsetof(Coroutine, cancelled) == 60, "cancel ABI");

typedef int (*Entry)(Output *, const Input *, void *, void *, void *);
typedef int (*NewState)(void **, void *);
typedef void (*DropState)(void *);

typedef struct {
    Entry call, dependencies;
    void (*body_drop)(Output *);
    NewState module_new;
    DropState module_drop;
    NewState application_new;
    DropState application_drop;
    NewState request_new;
    DropState request_drop;
    Entry request_cleanup;
} Route;

enum { PENDING = -1, INACTIVE = -2, OUT_OF_MEMORY = 8, CANCELLED = 21 };
static unsigned allocations, fail_at;

void *probe_malloc(size_t size) {
    return ++allocations == fail_at ? NULL : malloc(size);
}

void *probe_calloc(size_t count, size_t size) {
    return ++allocations == fail_at ? NULL : calloc(count, size);
}

void *probe_realloc(void *old, size_t size) {
    return ++allocations == fail_at ? NULL : realloc(old, size);
}

static uint64_t trace(const Route *routes, void *module) {
    Output output = {0};
    assert(routes[1].call(&output, NULL, module, NULL, NULL) == 0);
    return output.value;
}

static unsigned scenario(const Route *routes, unsigned cancel_at, unsigned fail) {
    const Route *work = &routes[0];
    void *module = NULL, *frame = NULL;
    Output empty = {0};
    assert(work->module_new(&module, NULL) == 0 && module);
    assert(routes[2].call(&empty, NULL, module, NULL, NULL) == 0);
    assert(trace(routes, module) == 1);

    allocations = 0;
    fail_at = fail;
    int status = work->request_new(&frame, NULL);
    unsigned waiting = 0;
    Coroutine request = {0};
    Output *const control = (Output *)&request;
    if (status == 0) {
        const Input input[] = {{.number = 2, .present = 1}, {.present = 1}};
        status = work->call(control, input, module, NULL, frame);
        while (status == PENDING) {
            assert(request.continuation);
            assert(++waiting <= 4);
            assert(trace(routes, module) == 123);
            request.cancelled = waiting == cancel_at;
            status = work->call(control, NULL, module, NULL, frame);
            if (request.cancelled) {
                assert(status == CANCELLED);
            }
        }
        assert(!request.continuation);
        assert(work->call(control, NULL, module, NULL, frame) == INACTIVE);
    }
    unsigned attempts = allocations;
    fail_at = 0;

    unsigned before_cleanup = trace(routes, module);
    assert(before_cleanup == 1 || before_cleanup == 1234);
    if (fail) {
        assert(status == OUT_OF_MEMORY);
    } else if (cancel_at) {
        assert(waiting == cancel_at && status == CANCELLED && before_cleanup == 1234);
    } else {
        assert(waiting == 4 && status == 0 && request.output.value == 26 && before_cleanup == 1234);
    }

    if (frame) {
        assert(work->request_cleanup(&empty, NULL, module, NULL, frame) == 0);
        work->request_drop(frame);
    }
    assert(trace(routes, module) == (before_cleanup == 1 ? 1 : 12345));
    assert(routes[3].call(&empty, NULL, module, NULL, NULL) == 0);
    assert(trace(routes, module) == (before_cleanup == 1 ? 16 : 123456));
    work->module_drop(module);
    return attempts;
}

int pyr_service_run(int argc, const char **argv, const Route *routes, size_t count,
                    const uint8_t *metadata, size_t length) {
    (void)argc;
    (void)argv;
    assert(metadata && length && count == 4);
    for (unsigned site = 1; site <= 4; ++site) {
        scenario(routes, site, 0);
    }
    unsigned allocations = scenario(routes, 0, 0);
    assert(allocations >= 5);
    for (unsigned ordinal = 1; ordinal <= allocations; ++ordinal) {
        scenario(routes, 0, ordinal);
        scenario(routes, 0, 0);
    }
    printf("Native callback ABI: 4 cancellation sites, %u injected allocations with recovery\n", allocations);
    return 0;
}
