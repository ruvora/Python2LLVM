#ifndef PYR_HTTP_V1_H
#define PYR_HTTP_V1_H

#include <stdint.h>

#define PYR_HTTP_ABI_VERSION 1u

typedef struct PyrHttpRequest PyrHttpRequest;
typedef struct PyrHttpStream PyrHttpStream;
typedef struct PyrHttpAppFrame PyrHttpAppFrame;

typedef struct {
    const uint8_t *data;
    uint64_t length;
} PyrHttpSpan;

/* Same field types and offsets as V175 PyrBytes. */
typedef struct {
    const uint8_t *data;
    uint64_t length;
    void *allocation;
} PyrHttpBytes;

typedef struct {
    PyrHttpSpan name;
    PyrHttpSpan value;
} PyrHttpHeader;

typedef struct {
    PyrHttpSpan method;
    PyrHttpSpan path;
    PyrHttpSpan query;
    uint64_t header_count;
} PyrHttpRequestView;

typedef struct {
    uint64_t generation;
    uint32_t kind;
    int32_t status;
} PyrHttpEvent;

typedef struct {
    const PyrHttpHeader *headers;
    uint64_t header_count;
    uint16_t status;
} PyrHttpResponseHead;

/* ABI fields and return values use fixed-width integers, not C enum types. */
enum {
    PYR_HTTP_OK = 0,
    PYR_HTTP_WAIT = 1,
    PYR_HTTP_END = 2,
    PYR_HTTP_CANCELLED = 3,
    PYR_HTTP_STALE = 4,
    PYR_HTTP_INVALID = -1,
    PYR_HTTP_IO_ERROR = -2,
    PYR_HTTP_NO_MEMORY = -3,
    PYR_HTTP_TIMEOUT = -4,
};

enum {
    PYR_HTTP_BODY_READY = 1,
    PYR_HTTP_WRITE_READY = 2,
    /* A CANCELLED result can follow a final send skipped on peer disconnect.
     * No body was accepted in that case. */
    PYR_HTTP_TRANSPORT_DONE = 3,
    PYR_HTTP_TRANSPORT_FAILED = 4,
    /* The HTTP body consumer accepted the last body frame. This is separate
     * from socket writes and peer receipt. */
    PYR_HTTP_BODY_ACCEPTED = 5,
    PYR_HTTP_TIMER_READY = 6,
    PYR_HTTP_SECOND_TIMER_READY = 7,
};

enum {
    PYR_HTTP_PREPARING = 1,
    PYR_HTTP_EXECUTING = 2,
    PYR_HTTP_RESPONSE_READY = 3,
    PYR_HTTP_PUBLISHED = 4,
    PYR_HTTP_TRANSMITTING = 5,
    PYR_HTTP_FINISHING = 6,
    PYR_HTTP_FINISHED = 7,
};

/* These phases track transport ownership, not the language's execution order. */
typedef struct {
    uint64_t generation;
    uint32_t phase;
    uint32_t cancellation_requested;
} PyrHttpFrameState;

/* Borrowed views last for the owning request's lifetime. Header order and
 * duplicates are preserved. Failed calls leave fresh output slots empty. */
typedef struct {
    uint32_t abi_version;
    uint32_t table_size;
    int32_t (*request_view)(const PyrHttpRequest *, PyrHttpRequestView *);
    int32_t (*request_header)(const PyrHttpRequest *, uint64_t, PyrHttpHeader *);
    /* A positive limit bounds the next chunk. OK publishes owned bytes, END
     * means EOF, WAIT registers readiness for this generation. */
    int32_t (*read_body)(PyrHttpStream *, uint64_t generation, uint64_t limit, PyrHttpBytes *);
    /* Header spans are borrowed for this call. OK publishes the head once. */
    int32_t (*publish_head)(PyrHttpStream *, const PyrHttpResponseHead *);
    /* OK takes the complete buffer and clears its slot. WAIT and errors keep
     * ownership with the caller. The host tracks partial socket writes. */
    int32_t (*write_body)(PyrHttpStream *, uint64_t generation, PyrHttpBytes *);
    /* OK accepts end-of-body. Transport completion is reported separately. */
    int32_t (*finish_body)(PyrHttpStream *);
    void (*drop_bytes)(PyrHttpBytes *);
} PyrHttpHostV1;

/* All callbacks run on the frame's owning executor. start publishes a frame
 * on OK or WAIT only. cancel is delivered at most once for a live generation;
 * drop runs once after synchronous or deferred cleanup has terminated. */
typedef struct {
    uint32_t abi_version;
    uint32_t table_size;
    int32_t (*start)(const PyrHttpHostV1 *, const PyrHttpRequest *, PyrHttpStream *,
                     uint64_t generation, PyrHttpAppFrame **);
    int32_t (*resume)(PyrHttpAppFrame *, const PyrHttpEvent *);
    int32_t (*cancel)(PyrHttpAppFrame *, uint64_t generation);
    void (*drop)(PyrHttpAppFrame *);
} PyrHttpAppV1;

/* Initialize a zeroed slot, or reuse a finished slot with a newer generation. */
int32_t pyr_http_frame_init(PyrHttpFrameState *frame, uint64_t generation);
int32_t pyr_http_frame_event(const PyrHttpFrameState *frame, uint64_t generation);
int32_t pyr_http_frame_cancel(PyrHttpFrameState *frame, uint64_t generation);
int32_t pyr_http_frame_advance(PyrHttpFrameState *frame, uint32_t next_phase);

#endif
