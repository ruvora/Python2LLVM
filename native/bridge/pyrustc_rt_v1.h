#ifndef PYRUSTC_RT_V1_H
#define PYRUSTC_RT_V1_H
#include <stdint.h>

typedef struct PyrContext PyrContext;
typedef struct PyrHandle { uint64_t context_id; uint64_t token; } PyrHandle;
typedef uint32_t PyrStatus;

#define PYR_V1_OK UINT32_C(0)
#define PYR_V1_BAD_ARGUMENT UINT32_C(1)
#define PYR_V1_WRONG_CONTEXT UINT32_C(2)
#define PYR_V1_STALE_HANDLE UINT32_C(3)
#define PYR_V1_INCORRECT_TYPE UINT32_C(4)
#define PYR_V1_OUT_OF_RANGE UINT32_C(5)
#define PYR_V1_WRONG_THREAD UINT32_C(6)
#define PYR_V1_BUSY UINT32_C(7)
#define PYR_V1_RUNTIME_ERROR UINT32_C(8)
#define PYR_V1_EXHAUSTED UINT32_C(9)

/* Caller keeps contexts live, uses the owner thread, and supplies valid,
 * aligned, non-overlapping pointer arguments. Output changes only on success.
 * Copied token bytes do not duplicate ownership. There is no concurrent close. */
uint32_t pyr_v1_abi_version(void);
PyrStatus pyr_v1_open(PyrContext **out);
PyrStatus pyr_v1_box_i64(PyrContext *ctx, int64_t value, PyrHandle *out);
PyrStatus pyr_v1_unbox_i64(PyrContext *ctx, const PyrHandle *handle, int64_t *out);
PyrStatus pyr_v1_release(PyrContext *ctx, const PyrHandle *handle);
PyrStatus pyr_v1_close(PyrContext **ctx);

#endif
