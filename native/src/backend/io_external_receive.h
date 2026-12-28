#ifndef PYR_NATIVE_IO_EXTERNAL_RECEIVE_H
#define PYR_NATIVE_IO_EXTERNAL_RECEIVE_H

#include "io_task_support.h"

typedef struct PyrExternalReceive PyrExternalReceive;

/* Frame and reactor operations have a single scheduler owner. The reactor
 * outlives waiting frames. A nonzero generation is passed only on readiness.
 * Start publishes into a NULL slot. Take moves into an unowned bytes slot.
 * Drop is the final frame operation, including after cancellation or failure.
 */
#define PYR_RECEIVE_ABI(prefix) \
    int prefix##_start(PyrExternalReceive **out, PyrReactor *reactor, \
                       int64_t port, int64_t limit, int64_t timeout_ms); \
    int prefix##_event(PyrExternalReceive *frame, uint64_t generation); \
    int prefix##_expire(PyrExternalReceive *frame); \
    int prefix##_info(PyrExternalReceive *frame, uint64_t *generation, int64_t *deadline); \
    int prefix##_cancel(PyrExternalReceive *frame); \
    int prefix##_take(PyrExternalReceive *frame, PyrBytes *out); \
    int prefix##_drop(PyrExternalReceive *frame)

PYR_RECEIVE_ABI(pyr_external_receive);
PYR_RECEIVE_ABI(pyr_generated_receive);
#undef PYR_RECEIVE_ABI

typedef int (*PyrReceiveConcat)(PyrBytes *, const unsigned char *, uint64_t, const unsigned char *, uint64_t);
int pyr_external_receive_start_concat(PyrExternalReceive **out, PyrReactor *reactor,
    int64_t port, int64_t limit, int64_t timeout, const unsigned char *first, uint64_t first_length,
    const unsigned char *second, uint64_t second_length, PyrReceiveConcat concat);

#endif
