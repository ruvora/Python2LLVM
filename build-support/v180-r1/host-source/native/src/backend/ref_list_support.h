#ifndef PYR_NATIVE_REF_LIST_SUPPORT_H
#define PYR_NATIVE_REF_LIST_SUPPORT_H

#include "list_support.h"
#include "strdict_support.h"

typedef struct {
    PyrKeyView view;
    void **move;
    uint64_t program_static;
} PyrRefInput;

enum PyrRefLayout {
    PYR_REF_WIDE = 0,
    PYR_REF_STATIC = 1,
    PYR_REF_WHOLE = 2,
    PYR_REF_RANGE = 3,
    PYR_REF_PACKED = 4,
};

enum { PYR_REF_PROGRAM_STATIC = 1, PYR_REF_LITERAL_VIEW = 2 };

void pyr_native_ref_owner_drop(void *owner);
int pyr_native_ref_list_new(PyrList **out, const PyrRefInput *items, uint64_t count, uint64_t shared);
void pyr_native_ref_list_drop(PyrList *list);
void pyr_native_ref_list_release(PyrList *list);
int pyr_native_ref_list_read(PyrKeyView *out, const PyrList *list, int64_t index, uint64_t borrow);
int pyr_native_ref_list_write(PyrList *list, int64_t index, const PyrRefInput *input);
int pyr_native_ref_list_append(PyrList *list, const PyrRefInput *input);
int pyr_native_ref_list_pop(PyrKeyView *out, PyrList *list, int64_t index);
int pyr_native_ref_list_slice(PyrList **out, const PyrList *list, int64_t lower, int64_t upper,
                              uint64_t step, uint64_t shared);

int pyr_native_ref_list_new_layout(PyrList **out, const PyrRefInput *items, uint64_t count,
                                   uint64_t shared, uint64_t layout);
int pyr_native_ref_list_init_layout(PyrList *list, const PyrRefInput *items, uint64_t count,
                                    uint64_t layout);
void pyr_native_ref_list_clear_layout(PyrList *list, uint64_t layout);
void pyr_native_ref_list_drop_layout(PyrList *list, uint64_t layout);
void pyr_native_ref_list_release_layout(PyrList *list, uint64_t layout);
int pyr_native_ref_list_read_layout(PyrKeyView *out, const PyrList *list, int64_t index,
                                    uint64_t borrow, uint64_t layout);
int pyr_native_ref_list_write_layout(PyrList *list, int64_t index, const PyrRefInput *input,
                                     uint64_t layout);
int pyr_native_ref_list_append_layout(PyrList *list, const PyrRefInput *input, uint64_t layout);
int pyr_native_ref_list_reserve_compact(PyrList *list, uint64_t stride);
int pyr_native_ref_list_pop_layout(PyrKeyView *out, PyrList *list, int64_t index, uint64_t layout);
int pyr_native_ref_list_slice_layout(PyrList **out, const PyrList *source, int64_t lower,
                                     int64_t upper, uint64_t step, uint64_t shared, uint64_t layout);

#endif
