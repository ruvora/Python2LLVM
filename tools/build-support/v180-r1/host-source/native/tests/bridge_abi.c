#include "../bridge/pyrustc_rt_v1.h"
#include <assert.h>
#include <stddef.h>

_Static_assert(sizeof(PyrHandle) == 16, "token width");
_Static_assert(_Alignof(PyrHandle) == 8, "token alignment");
_Static_assert(offsetof(PyrHandle, token) == 8, "token offset");
_Static_assert(sizeof(PyrStatus) == 4, "status width");

int main(void) {
    PyrContext *context = NULL;
    PyrHandle token;
    int64_t value = 77;
    assert(pyr_v1_abi_version() == 1);
    assert(pyr_v1_open(&context) == PYR_V1_OK);
    assert(pyr_v1_box_i64(context, INT64_MIN, &token) == PYR_V1_OK);
    assert(pyr_v1_close(&context) == PYR_V1_BUSY);
    assert(pyr_v1_unbox_i64(context, &token, &value) == PYR_V1_OK);
    assert(value == INT64_MIN);
    assert(pyr_v1_release(context, &token) == PYR_V1_OK);
    value = 77;
    assert(pyr_v1_unbox_i64(context, &token, &value) == PYR_V1_STALE_HANDLE);
    assert(value == 77);
    assert(pyr_v1_close(&context) == PYR_V1_OK);
    assert(context == NULL);
}
