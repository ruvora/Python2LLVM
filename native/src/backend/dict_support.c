#include "dict_support.h"

#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#ifdef PYR_DICT_RECORD_VALUES
#include "record_owner.h"
#endif

_Static_assert(sizeof(PyrDict) == 64 && _Alignof(PyrDict) == 8, "dict ABI");
_Static_assert(sizeof(PyrDictEntry) == 16 && offsetof(PyrDictEntry, value) == 8, "dict entry ABI");
_Static_assert(offsetof(PyrDict, entries) == 8 && offsetof(PyrDict, len) == 24, "dict field ABI");

#define TOMBSTONE UINT32_MAX
#define MAX_ROWS ((uint64_t)UINT32_MAX - 1)

enum { MEMORY_ERROR = 8, KEY_ERROR = 12, DICT_SIZE = 13 };

typedef struct {
    uint64_t references;
    PyrDict object;
} SharedDict;

#ifdef PYR_DICT_RECORD_VALUES
_Static_assert(sizeof(SharedDict) == 72 && offsetof(SharedDict, object) == 8, "shared record dict ABI");
#endif

typedef struct {
    size_t bucket;
    int64_t row;
} Search;

#ifdef PYR_DICT_MEASURE
extern void pyr_dict_probe_steps(uint64_t steps);
extern void pyr_dict_storage_change(int rehashed, int compacted, uint64_t bytes);
#else
static void pyr_dict_probe_steps(uint64_t steps) { (void)steps; }
static void pyr_dict_storage_change(int rehashed, int compacted, uint64_t bytes) {
    (void)rehashed;
    (void)compacted;
    (void)bytes;
}
#endif

static uint64_t hash_key(int64_t key) {
    uint64_t x = (uint64_t)key;
    x ^= x >> 30;
    x *= UINT64_C(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x *= UINT64_C(0x94d049bb133111eb);
    return x ^ (x >> 31);
}

static Search probe(const PyrDict *dict, int64_t key) {
    if (!dict->bucket_cap) {
        pyr_dict_probe_steps(0);
        return (Search){0, -1};
    }
    size_t mask = (size_t)dict->bucket_cap - 1;
    uint64_t hash = hash_key(key);
    size_t index = (size_t)hash & mask;
    // The odd stride visits every bucket even if keys share their starting bucket.
    size_t stride = (size_t)((hash >> 32) | 1) & mask;
    size_t available = SIZE_MAX;
    for (size_t steps = 0; steps < dict->bucket_cap; ++steps) {
        uint32_t reference = dict->buckets[index];
        if (!reference) {
            pyr_dict_probe_steps(steps + 1);
            return (Search){available == SIZE_MAX ? index : available, -1};
        }
        if (reference == TOMBSTONE) {
            if (available == SIZE_MAX) {
                available = index;
            }
        } else {
            uint32_t row = reference - 1;
            if (dict->entries[row].key == key) {
                pyr_dict_probe_steps(steps + 1);
                return (Search){index, row};
            }
        }
        index = (index + stride) & mask;
    }
    pyr_dict_probe_steps(dict->bucket_cap);
    return (Search){available, -1};
}

static size_t bits_bytes(uint64_t rows) { return (size_t)((rows + 7) / 8); }

static int is_live(const PyrDict *dict, uint64_t row) {
    return (dict->live[row / 8] >> (row % 8)) & 1;
}

static void mark(PyrDict *dict, uint64_t row) {
    dict->live[row / 8] |= (uint8_t)(1u << (row % 8));
}

static void clear(PyrDict *dict, uint64_t row) {
    dict->live[row / 8] &= (uint8_t)~(1u << (row % 8));
}

static uint64_t occupancy_limit(uint64_t cap) { return cap - cap / 4; }

static void release_storage(PyrDict *dict PYR_DICT_MODE_PARAMETER) {
#ifdef PYR_DICT_RECORD_VALUES
    if (mode != PYR_RECORD_BORROWED) {
        for (uint64_t row = 0; row < dict->entry_len; ++row) {
            if (is_live(dict, row)) pyr_record_slot_drop(dict->entries[row].value, mode);
        }
    }
#endif
    free(dict->buckets);
    free(dict->entries);
}

static int capacities(const PyrDict *dict, uint64_t additional, int compact,
                      uint64_t *rows, uint64_t *buckets) {
    uint64_t used_rows = compact ? dict->len : dict->entry_len;
    if (additional > MAX_ROWS - used_rows) {
        return DICT_SIZE;
    }
    uint64_t needed = used_rows + additional;
    *rows = dict->entry_cap ? dict->entry_cap : 4;
    while (*rows < needed) {
        *rows = *rows <= MAX_ROWS / 2 ? *rows * 2 : MAX_ROWS;
    }
    *buckets = dict->bucket_cap ? dict->bucket_cap : 8;
    while (occupancy_limit(*buckets) < dict->len + additional) {
        if (*buckets > (uint64_t)PTRDIFF_MAX / 8) {
            return DICT_SIZE;
        }
        *buckets *= 2;
    }
    return *rows > ((uint64_t)PTRDIFF_MAX - bits_bytes(*rows)) / sizeof(PyrDictEntry)
        ? DICT_SIZE : 0;
}

// Prepare every affected allocation before replacing any published pointer.
static int reserve(PyrDict *dict, uint64_t additional, int compact, int rehash) {
    uint64_t rows, buckets;
    int status = capacities(dict, additional, compact, &rows, &buckets);
    if (status) {
        return status;
    }
    PyrDict next = *dict;
    int move_rows = rows != dict->entry_cap || compact;
    int move_buckets = buckets != dict->bucket_cap || rehash || compact;
    if (move_rows) {
        size_t row_bytes = (size_t)rows * sizeof(*next.entries);
        size_t live_bytes = bits_bytes(rows);
        next.entries = malloc(row_bytes + live_bytes);
        if (!next.entries) {
            status = MEMORY_ERROR;
            goto failed;
        }
        // The entries and their bitmap always move together. Only entries owns
        // an allocation; live is the aligned block's byte-addressable tail.
        next.live = (uint8_t *)next.entries + row_bytes;
        memset(next.live, 0, live_bytes);
        next.entry_cap = rows;
        if (compact) {
            next.entry_len = 0;
            for (uint64_t i = 0; i < dict->entry_len; ++i) {
                if (is_live(dict, i)) {
                    next.entries[next.entry_len] = dict->entries[i];
                    mark(&next, next.entry_len++);
                }
            }
        } else if (dict->entry_len) {
            memcpy(next.entries, dict->entries, (size_t)dict->entry_len * sizeof(*next.entries));
            memcpy(next.live, dict->live, bits_bytes(dict->entry_len));
        }
    }
    if (move_buckets) {
        next.buckets = calloc((size_t)buckets, sizeof(*next.buckets));
        if (!next.buckets) {
            status = MEMORY_ERROR;
            goto failed;
        }
        next.bucket_cap = buckets;
        next.bucket_used = next.len;
        for (uint64_t row = 0; row < next.entry_len; ++row) {
            if (is_live(&next, row)) {
                Search found = probe(&next, next.entries[row].key);
                next.buckets[found.bucket] = (uint32_t)(row + 1);
            }
        }
    }
    PyrDict old = *dict;
    *dict = next;
    uint64_t copied = move_rows ? (compact ? next.len : old.entry_len) * sizeof(*next.entries) : 0;
    if (move_rows && !compact) {
        copied += bits_bytes(old.entry_len);
    }
    pyr_dict_storage_change(move_buckets && old.bucket_cap != 0, compact, copied);
    if (move_buckets) {
        free(old.buckets);
    }
    if (move_rows) {
        free(old.entries);
    }
    return 0;

failed:
    if (move_buckets && next.buckets != dict->buckets) {
        free(next.buckets);
    }
    if (move_rows) {
        free(next.entries);
    }
    return status;
}

int pyr_native_dict_new(PyrDict **out, uint64_t capacity, uint64_t shared) {
    *out = NULL;
    void *base = malloc(shared ? sizeof(SharedDict) : sizeof(PyrDict));
    if (!base) {
        return MEMORY_ERROR;
    }
    PyrDict *dict = base;
    if (shared) {
        SharedDict *owner = base;
        owner->references = 1;
        dict = &owner->object;
    }
    *dict = (PyrDict){0};
    int status = capacity ? reserve(dict, capacity, 0, 0) : 0;
    if (status) {
        free(base);
        return status;
    }
    *out = dict;
    return 0;
}

void pyr_native_dict_drop(PyrDict *dict PYR_DICT_MODE_PARAMETER) {
    if (dict) {
        release_storage(dict PYR_DICT_MODE_ARGUMENT);
        free(dict);
    }
}

static SharedDict *header(PyrDict *dict) {
    return (SharedDict *)((unsigned char *)dict - offsetof(SharedDict, object));
}

void pyr_native_dict_retain(PyrDict *dict) {
    if (dict) {
        ++header(dict)->references;
    }
}

void pyr_native_dict_release(PyrDict *dict PYR_DICT_MODE_PARAMETER) {
    if (dict) {
        SharedDict *owner = header(dict);
        if (--owner->references == 0) {
            release_storage(dict PYR_DICT_MODE_ARGUMENT);
            free(owner);
        }
    }
}

static void insert(PyrDict *dict, size_t bucket, int64_t key, PyrDictValue value) {
    uint64_t row = dict->entry_len;
    dict->entries[row] = (PyrDictEntry){key, value};
    mark(dict, row);
    dict->bucket_used += dict->buckets[bucket] == 0;
    dict->buckets[bucket] = (uint32_t)(row + 1);
    ++dict->entry_len;
    ++dict->len;
}

#ifdef PYR_DICT_RECORD_VALUES
int pyr_native_record_dict_replace(PyrDict *dict, uint64_t row, void *value,
                                   unsigned mode, void **value_move) {
    void *previous = dict->entries[row].value;
    if (previous == value) return 0;
    if (!pyr_record_slot_prepare(value, mode, value_move)) return DICT_SIZE;
    dict->entries[row].value = value;
    pyr_record_slot_commit(mode, value_move);
    pyr_record_slot_drop(previous, mode);
    return 0;
}
#else
// DictNew reserves one row per literal pair before calling fill.
void pyr_native_dict_fill(PyrDict *dict, int64_t key, uint64_t value) {
    Search found = probe(dict, key);
    if (found.row >= 0) {
        dict->entries[found.row].value = value;
    } else {
        insert(dict, found.bucket, key, value);
    }
}
#endif

int64_t pyr_native_dict_find(const PyrDict *dict, int64_t key) { return probe(dict, key).row; }

int pyr_native_dict_set(PyrDict *dict, int64_t key, PyrDictValue value
                        PYR_DICT_MODE_PARAMETER PYR_DICT_TRANSFER_PARAMETER) {
    Search found = probe(dict, key);
    if (found.row >= 0) {
#ifdef PYR_DICT_RECORD_VALUES
        return pyr_native_record_dict_replace(dict, (uint64_t)found.row, value, mode, value_move);
#else
        dict->entries[found.row].value = value;
        return 0;
#endif
    }
#ifdef PYR_DICT_RECORD_VALUES
    if (!pyr_record_slot_prepare(value, mode, value_move)) return DICT_SIZE;
#endif
    uint64_t dead = dict->entry_len - dict->len;
    int compact = dead && (dict->entry_len == MAX_ROWS || (dead >= 32 && dead >= dict->len));
    int rehash = !dict->bucket_cap || found.bucket == SIZE_MAX || dict->len >= occupancy_limit(dict->bucket_cap)
        || (dict->buckets[found.bucket] == 0 && dict->bucket_used >= occupancy_limit(dict->bucket_cap));
    if (compact || rehash || dict->entry_len == dict->entry_cap) {
        int status = reserve(dict, 1, compact, rehash);
        if (status) {
#ifdef PYR_DICT_RECORD_VALUES
            pyr_record_slot_abort(value, mode, value_move);
#endif
            return status;
        }
        if (compact || rehash) {
            found = probe(dict, key);
        }
    }
    insert(dict, found.bucket, key, value);
#ifdef PYR_DICT_RECORD_VALUES
    pyr_record_slot_commit(mode, value_move);
#endif
    return 0;
}

int pyr_native_dict_delete(PyrDict *dict, int64_t key PYR_DICT_MODE_PARAMETER) {
    Search found = probe(dict, key);
    if (found.row < 0) {
        return KEY_ERROR;
    }
    clear(dict, (uint64_t)found.row);
    dict->buckets[found.bucket] = TOMBSTONE;
    --dict->len;
#ifdef PYR_DICT_RECORD_VALUES
    pyr_record_slot_drop(dict->entries[found.row].value, mode);
#endif
    return 0;
}

#if defined(PYR_DICT_RECORD_VALUES) && defined(PYR_DICT_COMPOUND_VALUES)
static inline __attribute__((always_inline)) int prepare_insert(PyrDict *dict, int64_t key, Search *found) {
    uint64_t dead = dict->entry_len - dict->len;
    int compact = dead && (dict->entry_len == MAX_ROWS || (dead >= 32 && dead >= dict->len));
    int rehash = !dict->bucket_cap || found->bucket == SIZE_MAX || dict->len >= occupancy_limit(dict->bucket_cap)
        || (dict->buckets[found->bucket] == 0 && dict->bucket_used >= occupancy_limit(dict->bucket_cap));
    if (compact || rehash || dict->entry_len == dict->entry_cap) {
        int status = reserve(dict, 1, compact, rehash);
        if (status) return status;
        if (compact || rehash) *found = probe(dict, key);
    }
    return 0;
}

// The caller owns the proposed value for the duration of this transaction.
int pyr_native_record_dict_replace_take(PyrDict *dict, uint64_t row, void *value, void **removed) {
    *removed = NULL;
    void *previous = dict->entries[row].value;
    if (previous == value) return 0;
    if (!pyr_record_try_retain(value)) return DICT_SIZE;
    pyr_record_dict_event(PYR_RECORD_EVENT_RETAIN);
    dict->entries[row].value = value;
    *removed = previous;
    return 0;
}

int pyr_native_record_dict_set_take(PyrDict *dict, int64_t key, void *value, void **removed) {
    *removed = NULL;
    Search found = probe(dict, key);
    if (found.row >= 0) return pyr_native_record_dict_replace_take(dict, found.row, value, removed);
    if (!pyr_record_try_retain(value)) return DICT_SIZE;
    pyr_record_dict_event(PYR_RECORD_EVENT_RETAIN);
    int status = prepare_insert(dict, key, &found);
    if (status) {
        --*pyr_record_owners(value);
        pyr_record_dict_event(PYR_RECORD_EVENT_RELEASE);
        return status;
    }
    insert(dict, found.bucket, key, value);
    return 0;
}

int pyr_native_record_dict_delete_take(PyrDict *dict, int64_t key, void **removed) {
    *removed = NULL;
    Search found = probe(dict, key);
    if (found.row < 0) return KEY_ERROR;
    clear(dict, (uint64_t)found.row);
    dict->buckets[found.bucket] = TOMBSTONE;
    --dict->len;
    *removed = dict->entries[found.row].value;
    return 0;
}
#endif

int64_t pyr_native_dict_next(const PyrDict *dict, int64_t previous) {
    if (previous < -1) {
        return -1;
    }
    for (uint64_t row = (uint64_t)previous + 1; row < dict->entry_len; ++row) {
        if (is_live(dict, row)) {
            return (int64_t)row;
        }
    }
    return -1;
}
