#ifndef PYR_NATIVE_RECORD_OWNER_H
#define PYR_NATIVE_RECORD_OWNER_H

#include <stdint.h>
#include <stdlib.h>

/* Passed from the verified class plan, never stored in rows or descriptors. */
enum { PYR_RECORD_BORROWED, PYR_RECORD_OWNED, PYR_RECORD_SHARED };
enum { PYR_RECORD_EVENT_BORROW, PYR_RECORD_EVENT_MOVE, PYR_RECORD_EVENT_RETAIN,
       PYR_RECORD_EVENT_RELEASE, PYR_RECORD_EVENT_UNIQUE_FREE };

#ifdef PYR_RECORD_DICT_MEASURE
void pyr_record_dict_event(unsigned event);
#else
static inline void pyr_record_dict_event(unsigned event) { (void)event; }
#endif

static inline uint64_t *pyr_record_owners(void *record) {
    return (uint64_t *)((unsigned char *)record - sizeof(uint64_t));
}

static inline int pyr_record_try_retain(void *record) {
    uint64_t *count = pyr_record_owners(record);
    if (*count == UINT64_MAX) return 0;
    ++*count;
    return 1;
}

static inline void pyr_record_release(void *record) {
    uint64_t *count = pyr_record_owners(record);
    if (--*count == 0) free(count);
}

static inline int pyr_record_slot_prepare(void *record, unsigned mode, void **move) {
    if (mode != PYR_RECORD_SHARED || move) return 1;
    if (!pyr_record_try_retain(record)) return 0;
    pyr_record_dict_event(PYR_RECORD_EVENT_RETAIN);
    return 1;
}

static inline void pyr_record_slot_commit(unsigned mode, void **move) {
    if (move) {
        *move = NULL;
        pyr_record_dict_event(PYR_RECORD_EVENT_MOVE);
    } else if (mode == PYR_RECORD_BORROWED) {
        pyr_record_dict_event(PYR_RECORD_EVENT_BORROW);
    }
}

static inline void pyr_record_slot_drop(void *record, unsigned mode) {
    if (mode == PYR_RECORD_SHARED) {
        pyr_record_dict_event(PYR_RECORD_EVENT_RELEASE);
        pyr_record_release(record);
    } else if (mode == PYR_RECORD_OWNED) {
        pyr_record_dict_event(PYR_RECORD_EVENT_UNIQUE_FREE);
        free(record);
    }
}

static inline void pyr_record_slot_abort(void *record, unsigned mode, void **move) {
    if (mode == PYR_RECORD_SHARED && !move) pyr_record_slot_drop(record, mode);
}

#endif
