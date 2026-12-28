#include "pyr_http_v1.h"

int32_t pyr_http_frame_init(PyrHttpFrameState *frame, uint64_t generation) {
    if (!frame || !generation ||
        (frame->generation && (frame->phase != PYR_HTTP_FINISHED || generation <= frame->generation)))
        return PYR_HTTP_INVALID;
    *frame = (PyrHttpFrameState){generation, PYR_HTTP_PREPARING, 0};
    return PYR_HTTP_OK;
}

int32_t pyr_http_frame_event(const PyrHttpFrameState *frame, uint64_t generation) {
    if (!frame || !frame->generation || frame->phase < PYR_HTTP_PREPARING ||
        frame->phase > PYR_HTTP_FINISHED)
        return PYR_HTTP_INVALID;
    if (generation != frame->generation || frame->phase == PYR_HTTP_FINISHED)
        return PYR_HTTP_STALE;
    if (frame->cancellation_requested && frame->phase < PYR_HTTP_FINISHING)
        return PYR_HTTP_CANCELLED;
    return PYR_HTTP_OK;
}

int32_t pyr_http_frame_cancel(PyrHttpFrameState *frame, uint64_t generation) {
    int32_t status = pyr_http_frame_event(frame, generation);
    if (status != PYR_HTTP_OK)
        return status;
    if (frame->cancellation_requested)
        return PYR_HTTP_CANCELLED;
    frame->cancellation_requested = 1;
    return PYR_HTTP_OK;
}

int32_t pyr_http_frame_advance(PyrHttpFrameState *frame, uint32_t next_phase) {
    if (!frame || !frame->generation || frame->phase < PYR_HTTP_PREPARING ||
        frame->phase >= PYR_HTTP_FINISHED)
        return PYR_HTTP_INVALID;
    if (next_phase == PYR_HTTP_PUBLISHED && frame->cancellation_requested)
        return PYR_HTTP_CANCELLED;
    if (next_phase != frame->phase + 1 &&
        !(next_phase == PYR_HTTP_FINISHING && frame->phase < PYR_HTTP_FINISHING))
        return PYR_HTTP_INVALID;
    frame->phase = next_phase;
    return PYR_HTTP_OK;
}
