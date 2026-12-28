/* Wrap only the measured application's calls into its compiled C storage. */
#define PYR_STRDICT_REFERENCE_VALUES
#include "../src/backend/strdict_support.h"
#include <inttypes.h>
#include <stddef.h>
#include <stdio.h>

static uint64_t key_moves, value_moves, copied_key_bytes, relocated_bytes, descriptor_changes;

int __real_pyr_native_strrefdict_set(PyrStringDict *, const PyrKeyView *, const PyrKeyView *,
                                    uint64_t, uint64_t, void **, void **);
int __real_pyr_native_strrefdict_replace(PyrStringDict *, uint64_t, const PyrKeyView *, uint64_t, void **);

int __wrap_pyr_native_strrefdict_set(PyrStringDict *dict, const PyrKeyView *key, const PyrKeyView *value,
                                    uint64_t static_key, uint64_t static_value,
                                    void **key_move, void **value_move) {
    uint64_t live = dict->len, used = dict->entry_len;
    uintptr_t rows = (uintptr_t)dict->entries;
    const int moving_key = key_move && *key_move && key_move != value_move;
    const int moving_value = value_move && *value_move;
    int status = __real_pyr_native_strrefdict_set(dict, key, value, static_key, static_value,
                                                 key_move, value_move);
    if (status) return status;
    const int moved_key = moving_key && !*key_move;
    key_moves += moved_key;
    value_moves += moving_value && !*value_move;
    if (dict->len != live && !moved_key) {
        const PyrStoredStringEntry *entry = &dict->entries[dict->entry_len - 1];
        uint64_t extent = entry->extent >> 3;
        uint64_t width = entry->extent & 7;
        if (entry->owner) copied_key_bytes += width ? extent * width : extent;
    }
    if (rows != (uintptr_t)dict->entries) {
        ++descriptor_changes;
        relocated_bytes += (dict->entry_len == used + 1 ? used : live) * sizeof(*dict->entries);
    }
    return status;
}

int __wrap_pyr_native_strrefdict_replace(PyrStringDict *dict, uint64_t row, const PyrKeyView *value,
                                        uint64_t static_value, void **value_move) {
    const int moving_value = value_move && *value_move;
    int status = __real_pyr_native_strrefdict_replace(dict, row, value, static_value, value_move);
    value_moves += !status && moving_value && !*value_move;
    return status;
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "{\"key_moves\":%" PRIu64 ",\"value_moves\":%" PRIu64
            ",\"key_copy_bytes\":%" PRIu64 ",\"relocated_row_bytes\":%" PRIu64
            ",\"entry_allocations\":%" PRIu64 "}\n",
            key_moves, value_moves, copied_key_bytes, relocated_bytes, descriptor_changes);
}
