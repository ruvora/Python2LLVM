#include <assert.h>
#include <stdint.h>
#include <stdio.h>

#define PYR_DICT_RECORD_VALUES
#include "dict_support.h"
#define PYR_STRDICT_RECORD_VALUES
#include "strdict_support.h"
#include "list_support.h"
#include "record_owner.h"

int pyr_native_record_dict_set_take(PyrDict *, int64_t, void *, void **);
int pyr_native_record_dict_delete_take(PyrDict *, int64_t, void **);
int pyr_native_compound_list_slice(PyrList **, const PyrList *, int64_t, int64_t,
                                    uint64_t, uint64_t, PyrList *);

int pyr_native_strrecord_dict_set_take(PyrStringDict *, const PyrKeyView *, void *,
                                      uint64_t, void **, void **);
int pyr_native_strrecord_dict_delete_take(PyrStringDict *, const PyrKeyView *, void **);

static unsigned retains, releases;
void pyr_record_dict_event(unsigned event) {
    assert(event != PYR_RECORD_EVENT_UNIQUE_FREE);
    retains += event == PYR_RECORD_EVENT_RETAIN;
    releases += event == PYR_RECORD_EVENT_RELEASE;
}

static PyrKeyView key(unsigned number, unsigned char bytes[8]) {
    int length = snprintf((char *)bytes, 8, "k%u", number);
    return (PyrKeyView){bytes, (uint64_t)length, 9, (uint64_t)length, NULL};
}

static void relocation(void) {
    uint64_t allocation[2] = {1, 42};
    void *record = &allocation[1];
    PyrDict *ints;
    PyrStringDict *strings;
    assert(pyr_native_dict_new(&ints, 0, 0) == 0);
    assert(pyr_native_strdict_new(&strings, 0, 0) == 0);
    void *prior;
    unsigned char bytes[8];
    unsigned before = retains;
    for (unsigned i = 0; i < 70; ++i) {
        PyrKeyView view = key(i, bytes);
        assert(pyr_native_record_dict_set_take(ints, i, record, &prior) == 0 && !prior);
        assert(pyr_native_strrecord_dict_set_take(strings, &view, record, 0, NULL, &prior) == 0 && !prior);
    }
    assert(retains - before == 140 && allocation[0] == 141);
    for (unsigned i = 0; i < 65; ++i) {
        PyrKeyView view = key(i, bytes);
        assert(pyr_native_record_dict_delete_take(ints, i, &prior) == 0 && prior == record);
        --*pyr_record_owners(prior);
        assert(pyr_native_strrecord_dict_delete_take(strings, &view, &prior) == 0 && prior == record);
        --*pyr_record_owners(prior);
    }
    before = retains;
    unsigned released = releases;
    PyrKeyView view = key(99, bytes);
    assert(pyr_native_record_dict_set_take(ints, 99, record, &prior) == 0 && !prior);
    assert(pyr_native_strrecord_dict_set_take(strings, &view, record, 0, NULL, &prior) == 0 && !prior);
    assert(ints->entry_len == 6 && strings->entry_len == 6);
    assert(retains - before == 2 && releases == released && allocation[0] == 13);
    for (unsigned i = 65; i <= 99; i = i == 69 ? 99 : i + 1) {
        view = key(i, bytes);
        assert(pyr_native_record_dict_delete_take(ints, i, &prior) == 0 && prior == record);
        --*pyr_record_owners(prior);
        assert(pyr_native_strrecord_dict_delete_take(strings, &view, &prior) == 0 && prior == record);
        --*pyr_record_owners(prior);
    }
    assert(allocation[0] == 1 && allocation[1] == 42);
    pyr_native_dict_drop(ints, PYR_RECORD_BORROWED);
    pyr_native_strdict_drop(strings, PYR_RECORD_BORROWED);
    puts("integer and string compaction: 2 inserted references, 2 retains, 0 releases");
}

int main(void) {
    uint64_t first[2] = {1, 7};
    uint64_t saturated[2] = {UINT64_MAX, 8};
    void *first_ref = &first[1];
    void *saturated_ref = &saturated[1];
    void *items[] = {first_ref, saturated_ref};
    PyrList list = {.data = items, .len = 2, .cap = 2};
    PyrList *out = &list;
    assert(pyr_native_compound_list_slice(&out, &list, 0, 2, 1, 0, NULL) != 0);
    assert(out == NULL && first[0] == 1 && saturated[0] == UINT64_MAX);
    assert(list.len == 2 && items[0] == first_ref && items[1] == saturated_ref);

    PyrDict *dict;
    assert(pyr_native_dict_new(&dict, 1, 0) == 0);
    void *previous;
    assert(pyr_native_record_dict_set_take(dict, 10, first_ref, &previous) == 0);
    assert(previous == NULL && dict->len == 1 && first[0] == 2);
    assert(pyr_native_record_dict_set_take(dict, 10, first_ref, &previous) == 0);
    assert(previous == NULL && first[0] == 2);
    assert(pyr_native_record_dict_set_take(dict, 10, saturated_ref, &previous) != 0);
    assert(previous == NULL && dict->len == 1 && first[0] == 2);
    assert(pyr_native_record_dict_delete_take(dict, 10, &previous) == 0);
    assert(previous == first_ref && dict->len == 0 && first[0] == 2);
    --*pyr_record_owners(previous);
    assert(first[0] == 1);
    pyr_native_dict_drop(dict, PYR_RECORD_BORROWED);
    relocation();
}
