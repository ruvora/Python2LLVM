#ifndef PYR_NATIVE_DICT_SUPPORT_H
#define PYR_NATIVE_DICT_SUPPORT_H

#include <stdint.h>

#ifdef PYR_DICT_RECORD_VALUES
#define PyrDictEntry PyrRecordDictEntry
#define PyrDict PyrRecordDict
#define pyr_native_dict_new pyr_native_record_dict_new
#define pyr_native_dict_drop pyr_native_record_dict_drop
#define pyr_native_dict_retain pyr_native_record_dict_retain
#define pyr_native_dict_release pyr_native_record_dict_release
#define pyr_native_dict_find pyr_native_record_dict_find
#define pyr_native_dict_set pyr_native_record_dict_set
#define pyr_native_dict_delete pyr_native_record_dict_delete
#define pyr_native_dict_next pyr_native_record_dict_next
#define PYR_DICT_MODE_PARAMETER , unsigned mode
#define PYR_DICT_MODE_ARGUMENT , mode
#define PYR_DICT_TRANSFER_PARAMETER , void **value_move
typedef void *PyrDictValue;
#else
#define PYR_DICT_MODE_PARAMETER
#define PYR_DICT_MODE_ARGUMENT
#define PYR_DICT_TRANSFER_PARAMETER
typedef uint64_t PyrDictValue;
#endif

typedef struct {
    int64_t key;
    PyrDictValue value;
} PyrDictEntry;

typedef struct {
    uint32_t *buckets;
    PyrDictEntry *entries;
    uint8_t *live;
    uint64_t len, entry_len, entry_cap, bucket_cap, bucket_used;
} PyrDict;

int pyr_native_dict_new(PyrDict **out, uint64_t reserve, uint64_t shared);
void pyr_native_dict_drop(PyrDict *dict PYR_DICT_MODE_PARAMETER);
void pyr_native_dict_retain(PyrDict *dict);
void pyr_native_dict_release(PyrDict *dict PYR_DICT_MODE_PARAMETER);
#ifdef PYR_DICT_RECORD_VALUES
int pyr_native_record_dict_replace(PyrDict *dict, uint64_t row, void *value,
                                   unsigned mode, void **value_move);
#else
void pyr_native_dict_fill(PyrDict *dict, int64_t key, PyrDictValue value);
#endif
int64_t pyr_native_dict_find(const PyrDict *dict, int64_t key);
int pyr_native_dict_set(PyrDict *dict, int64_t key, PyrDictValue value
                        PYR_DICT_MODE_PARAMETER PYR_DICT_TRANSFER_PARAMETER);
int pyr_native_dict_delete(PyrDict *dict, int64_t key PYR_DICT_MODE_PARAMETER);
int64_t pyr_native_dict_next(const PyrDict *dict, int64_t previous);

#endif
