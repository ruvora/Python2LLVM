#include "pyr_http_v1.h"
#include "bytes_support.h"
#include <assert.h>
#include <stddef.h>
#include <stdio.h>

_Static_assert(sizeof(PyrHttpBytes) == sizeof(PyrBytes), "bytes ABI size");
_Static_assert(_Alignof(PyrHttpBytes) == _Alignof(PyrBytes), "bytes ABI alignment");
_Static_assert(offsetof(PyrHttpBytes, data) == offsetof(PyrBytes, data), "bytes data offset");
_Static_assert(offsetof(PyrHttpBytes, length) == offsetof(PyrBytes, length), "bytes length offset");
_Static_assert(offsetof(PyrHttpBytes, allocation) == offsetof(PyrBytes, allocation), "bytes owner offset");

extern const uint64_t pyr_http_llvm_layout[12];
extern int32_t pyr_http_llvm_init(PyrHttpFrameState *, uint64_t);

int main(void) {
    const uint64_t layout[] = {
        sizeof(PyrHttpSpan), sizeof(PyrHttpBytes), sizeof(PyrHttpHeader),
        sizeof(PyrHttpRequestView), sizeof(PyrHttpEvent), sizeof(PyrHttpResponseHead),
        sizeof(PyrHttpFrameState), sizeof(PyrHttpHostV1), sizeof(PyrHttpAppV1),
        offsetof(PyrHttpResponseHead, status), offsetof(PyrHttpFrameState, phase),
        offsetof(PyrHttpFrameState, cancellation_requested),
    };
    for (size_t i = 0; i < sizeof(layout) / sizeof(*layout); ++i)
        assert(layout[i] == pyr_http_llvm_layout[i]);

    PyrHttpFrameState frame = {0};
    assert(pyr_http_frame_init(&frame, 0) == PYR_HTTP_INVALID);
    assert(pyr_http_llvm_init(&frame, 10) == PYR_HTTP_OK);
    assert(pyr_http_frame_init(&frame, 11) == PYR_HTTP_INVALID);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_PUBLISHED) == PYR_HTTP_INVALID);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_EXECUTING) == PYR_HTTP_OK);
    assert(pyr_http_frame_event(&frame, 9) == PYR_HTTP_STALE);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_RESPONSE_READY) == PYR_HTTP_OK);
    assert(pyr_http_frame_cancel(&frame, 10) == PYR_HTTP_OK);
    assert(pyr_http_frame_cancel(&frame, 10) == PYR_HTTP_CANCELLED);
    assert(pyr_http_frame_event(&frame, 10) == PYR_HTTP_CANCELLED);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_PUBLISHED) == PYR_HTTP_CANCELLED);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_FINISHING) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_FINISHED) == PYR_HTTP_OK);
    assert(pyr_http_frame_event(&frame, 10) == PYR_HTTP_STALE);
    assert(pyr_http_frame_init(&frame, 10) == PYR_HTTP_INVALID);
    assert(pyr_http_frame_init(&frame, 11) == PYR_HTTP_OK);
    assert(pyr_http_frame_event(&frame, 10) == PYR_HTTP_STALE);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_EXECUTING) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_RESPONSE_READY) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_PUBLISHED) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_PUBLISHED) == PYR_HTTP_INVALID);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_TRANSMITTING) == PYR_HTTP_OK);
    assert(pyr_http_frame_cancel(&frame, 11) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_RESPONSE_READY) == PYR_HTTP_INVALID);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_FINISHING) == PYR_HTTP_OK);
    assert(pyr_http_frame_advance(&frame, PYR_HTTP_FINISHED) == PYR_HTTP_OK);
    assert(pyr_http_frame_cancel(&frame, 11) == PYR_HTTP_STALE);
    puts("HTTP ABI v1 C/LLVM layouts, V175 bytes ABI, phase and cancellation checks: PASS");
}
