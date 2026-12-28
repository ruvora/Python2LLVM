#ifndef PYR_STRDICT_SUPPORT_H
#define PYR_STRDICT_SUPPORT_H

#include <stdint.h>

/* Internal compiler provenance flag. The ordinary static_key value of one
   borrows through the lifetime of the table and does not enter the hash memo. */
enum { PYR_STRDICT_PROGRAM_STATIC = 2 };
typedef struct {
    const unsigned char *data;
    uint64_t length, kind, auxiliary;
    void *owner;
} PyrKeyView;

#ifdef PYR_STRDICT_RECORD_VALUES
#define PyrStoredStringEntry PyrStoredRecordStringEntry
#define PyrStringDict PyrStringRecordDict
#define pyr_native_strdict_new pyr_native_strrecord_dict_new
#define pyr_native_strdict_drop pyr_native_strrecord_dict_drop
#define pyr_native_strdict_retain pyr_native_strrecord_dict_retain
#define pyr_native_strdict_release pyr_native_strrecord_dict_release
#define pyr_native_strdict_find pyr_native_strrecord_dict_find
#define pyr_native_strdict_find_parts pyr_native_strrecord_dict_find_parts
#define pyr_native_strdict_find_static_parts pyr_native_strrecord_dict_find_static_parts
#define pyr_native_strdict_set pyr_native_strrecord_dict_set
#define pyr_native_strdict_delete pyr_native_strrecord_dict_delete
#define pyr_native_strdict_next pyr_native_strrecord_dict_next
#define pyr_native_strdict_key pyr_native_strrecord_dict_key
#define pyr_native_strdict_key_error pyr_native_strrecord_dict_key_error
#define PYR_STRDICT_MODE_PARAMETER , unsigned mode
#define PYR_STRDICT_MODE_ARGUMENT , mode
#define PYR_STRDICT_TRANSFER_PARAMETER , void **value_move
typedef void *PyrStringDictValue;
#elif defined(PYR_STRDICT_REFERENCE_VALUES)
#define pyr_native_strdict_new pyr_native_strrefdict_new
#define pyr_native_strdict_drop pyr_native_strrefdict_drop
#define pyr_native_strdict_retain pyr_native_strrefdict_retain
#define pyr_native_strdict_release pyr_native_strrefdict_release
#define pyr_native_strdict_find pyr_native_strrefdict_find
#define pyr_native_strdict_find_parts pyr_native_strrefdict_find_parts
#define pyr_native_strdict_find_static_parts pyr_native_strrefdict_find_static_parts
#define pyr_native_strdict_set pyr_native_strrefdict_set
#define pyr_native_strdict_delete pyr_native_strrefdict_delete
#define pyr_native_strdict_next pyr_native_strrefdict_next
#define pyr_native_strdict_key pyr_native_strrefdict_key
#define pyr_native_strdict_key_error pyr_native_strrefdict_key_error
#ifdef PYR_STRDICT_PACKED_VALUES
typedef struct {
    const unsigned char *data;
    void *owner;
    uint64_t shape;
} PyrStringDictValue;
#else
typedef PyrKeyView PyrStringDictValue;
#endif
#else
typedef uint64_t PyrStringDictValue;
#endif

#ifndef PYR_STRDICT_RECORD_VALUES
#define PYR_STRDICT_MODE_PARAMETER
#define PYR_STRDICT_MODE_ARGUMENT
#define PYR_STRDICT_TRANSFER_PARAMETER
#endif

typedef struct {
    const unsigned char *data;
    uint64_t extent;
    void *owner;
    PyrStringDictValue value;
} PyrStoredStringEntry;

typedef struct {
    uint32_t *buckets;
    PyrStoredStringEntry *entries;
    unsigned char *live;
    uint64_t len, entry_len, entry_cap, bucket_cap, bucket_used;
} PyrStringDict;

int pyr_native_strdict_new(PyrStringDict **out, uint64_t reserve, uint64_t shared);
void pyr_native_strdict_drop(PyrStringDict *dict PYR_STRDICT_MODE_PARAMETER);
void pyr_native_strdict_retain(PyrStringDict *dict);
void pyr_native_strdict_release(PyrStringDict *dict PYR_STRDICT_MODE_PARAMETER);
int64_t pyr_native_strdict_find(const PyrStringDict *dict, const PyrKeyView *key);
int64_t pyr_native_strdict_find_parts(const PyrStringDict *dict, const unsigned char *data,
                                    uint64_t points, uint64_t kind, uint64_t auxiliary);
int64_t pyr_native_strdict_find_static_parts(const PyrStringDict *dict, const unsigned char *data,
                                            uint64_t points, uint64_t kind, uint64_t auxiliary);
#ifdef PYR_STRDICT_REFERENCE_VALUES
int64_t pyr_native_strrefdict_find_static_window(const PyrStringDict *dict,
    const unsigned char *data, uint64_t points, uint64_t kind, uint64_t auxiliary);
int pyr_native_strrefdict_delete_static(PyrStringDict *dict, const PyrKeyView *key);
#ifdef PYR_STRDICT_PACKED_VALUES
int pyr_native_strrefdict_reinsert_tail(PyrStringDict *dict, const unsigned char *data,
        uint64_t length, const unsigned char *value, uint64_t shape);
#endif
int pyr_native_strrefdict_value(PyrKeyView *out, const PyrStringDict *dict,
                               uint64_t index, uint64_t borrow);
int pyr_native_strrefdict_replace(PyrStringDict *dict, uint64_t index, const PyrKeyView *value,
                                 uint64_t static_value, void **value_move);
int pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *key, const PyrKeyView *value,
                          uint64_t static_key, uint64_t static_value,
                          void **key_move, void **value_move);
#else
int pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *key, PyrStringDictValue value,
                          uint64_t static_key, void **move PYR_STRDICT_MODE_PARAMETER PYR_STRDICT_TRANSFER_PARAMETER);
#ifdef PYR_STRDICT_RECORD_VALUES
int pyr_native_strrecord_dict_replace(PyrStringDict *dict, uint64_t index, void *value,
                                      unsigned mode, void **value_move);
#endif
#endif
int pyr_native_strdict_delete(PyrStringDict *dict, const PyrKeyView *key PYR_STRDICT_MODE_PARAMETER);
int64_t pyr_native_strdict_next(const PyrStringDict *dict, int64_t previous);
int pyr_native_strdict_key(PyrKeyView *out, const PyrStringDict *dict, uint64_t index);
void pyr_native_strdict_key_error(const char *file, unsigned line, PyrKeyView *key);

#endif
