/* One scheduler for generated and same-storage nested byte frames. */
#include "io_receive_program.h"
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>

enum { WIDTH = 8, LENGTH = 128, TIMEOUT_MS = 5000 };

static int start(PyrReceiveProgram **out, PyrReactor *reactor, int64_t first, int64_t second) {
#ifdef GENERATED
    return pyr_generated_program_start(out, reactor, first, second, LENGTH, TIMEOUT_MS);
#else
    const PyrReceiveStep steps[] = {{first, LENGTH, TIMEOUT_MS}, {second, LENGTH, TIMEOUT_MS}};
    return pyr_receive_program_start(out, reactor, steps, 2, 0, 1, pyr_native_bytes_concat);
#endif
}

#ifdef GENERATED
#define FRAME(operation) pyr_generated_program_##operation
#else
#define FRAME(operation) pyr_receive_program_##operation
#endif

uint64_t v176_measure_nested(int64_t first, int64_t second, size_t requests) {
    PyrReactor reactor = PYR_REACTOR_INIT;
    assert(pyr_reactor_open(&reactor) == 0);
    uint64_t total = 0;
    while (requests != 0) {
        PyrReceiveProgram *frames[WIDTH] = {0};
        size_t count = requests < WIDTH ? requests : WIDTH;
        for (size_t i = 0; i < count; ++i) {
            assert(start(&frames[i], &reactor, first, second) == 0);
        }
        size_t remaining = count;
        while (remaining) {
            uint64_t active[WIDTH] = {0};
            int64_t deadline = INT64_MAX;
            for (size_t i = 0; i < count; ++i) {
                if (!frames[i]) continue;
                int64_t time;
                int state = FRAME(info)(frames[i], &active[i], &time);
                if (state == PYR_TASK_COMPLETE) {
                    PyrBytes result = {0};
                    assert(FRAME(take)(frames[i], &result) == 0 && result.length == 2 * LENGTH);
                    total += result.length + result.data[0] + result.data[LENGTH];
                    free(result.allocation);
                    assert(FRAME(drop)(frames[i]) == 0);
                    frames[i] = NULL;
                    --remaining;
                } else {
                    assert(state == PYR_TASK_WAITING && active[i] != 0);
                    if (time < deadline) deadline = time;
                }
            }
            if (!remaining) break;
            PyrReady events[WIDTH];
            size_t ready = 0;
            assert(pyr_reactor_wait(&reactor, events, WIDTH, deadline, &ready) == 0 && ready);
            for (size_t event = 0; event < ready; ++event) {
                for (size_t index = 0; index < count; ++index) {
                    if (active[index] != events[event].generation) continue;
                    assert(frames[index] && FRAME(event)(frames[index], active[index]) == 0);
                    break;
                }
            }
        }
        requests -= count;
    }
    assert(pyr_reactor_close(&reactor) == 0);
    return total;
}
