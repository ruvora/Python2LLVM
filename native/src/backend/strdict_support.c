#define _GNU_SOURCE
#include "strdict_support.h"
#include "siphash.h"
#ifdef PYR_STRDICT_REFERENCE_VALUES
#include "string_owner.h"
#endif
#ifdef PYR_STRDICT_RECORD_VALUES
#include "record_owner.h"
#endif

#include <errno.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>

_Static_assert(sizeof(PyrStringDict) == 64 && offsetof(PyrStringDict, len) == 24, "dict layout");
#ifdef PYR_STRDICT_PACKED_VALUES
_Static_assert(sizeof(PyrStoredStringEntry) == 48 &&
               offsetof(PyrStoredStringEntry, value) == 24, "Key24 + Packed24 row");
#elif defined(PYR_STRDICT_REFERENCE_VALUES)
_Static_assert(sizeof(PyrStoredStringEntry) == 64 &&
               offsetof(PyrStoredStringEntry, value) == 24, "Key24 + Wide40 row");
#elif defined(PYR_STRDICT_RECORD_VALUES)
_Static_assert(sizeof(PyrStoredStringEntry) == 32 &&
               offsetof(PyrStoredStringEntry, value) == 24, "Key24 + record pointer row");
#else
_Static_assert(sizeof(PyrStoredStringEntry) == 32, "stored string row");
#endif
_Static_assert(sizeof(PyrKeyView) == 40, "string carrier");

enum { MEMORY_ERROR = 8, DICT_SIZE = 13, STRING_KEY_ERROR = 14, HASH_SEED_ERROR = 15 };
enum { ASCII = 9, UTF8 = 16, INDEXED = 17 };
#define STATIC_HASH_SLOTS 128
#ifdef PYR_STRDICT_REFERENCE_VALUES
// Reference-valued lookups can already skip the value runtime call. Reuse the
// memo for any nonempty program-lifetime key to shorten the remaining probe.
#define STATIC_HASH_MIN_BYTES 1
#else
#define STATIC_HASH_MIN_BYTES 64
#endif
#define TOMBSTONE UINT32_MAX
#define MAX_ROWS ((uint64_t)UINT32_MAX - 1)
#define MAX_COUNT (UINT64_MAX >> 3)
#ifndef PYR_STRDICT_FINGERPRINT_MIN
#define PYR_STRDICT_FINGERPRINT_MIN 64
#endif
#ifndef PYR_STRDICT_CACHE_MODE
#if defined(PYR_STRDICT_REFERENCE_VALUES) && !defined(PYR_STRREFDICT_COPY_COMPACTION)
#define PYR_STRDICT_CACHE_MODE 2
#else
#define PYR_STRDICT_CACHE_MODE 1
#endif
#endif

typedef struct {
    const unsigned char *body;
    const void *offsets;
    uint64_t points, bytes, offset_width;
} IndexedRoot;

/* width zero indicates UTF-8 bytes. Other widths indicate little-endian units. */
typedef struct {
    const unsigned char *data;
    uint64_t count;
    unsigned width;
} DirectKey;

typedef struct {
    uint64_t refs;
    PyrStringDict dict;
} SharedStringDict;

#ifdef PYR_STRDICT_RECORD_VALUES
_Static_assert(sizeof(SharedStringDict) == 72 && offsetof(SharedStringDict, dict) == 8, "shared string-record dict ABI");
#endif

typedef struct {
    size_t bucket;
    int64_t row;
} Search;

#ifdef PYR_STRREFDICT_TRACE_CPU
static struct {
    uint64_t probes, tombstones, vacant_probes, compactions, scanned_rows, moved_rows, moved_bytes;
    uint64_t live_on_compaction, dead_on_compaction, rebuild_hashes, rebuild_cache_hits;
    uint64_t encodes, decodes, scratch_allocations, descriptor_allocations, tail_deletions;
    uint64_t reinsert_tail_hits;
} cpu_trace;
#define COUNT(field, amount) (cpu_trace.field += (amount))
#else
#define COUNT(field, amount) ((void)0)
#endif

static uint64_t seed[2];
static int seeded;

static int seed_once(void) {
    if (seeded) return 0;
    unsigned char *out = (unsigned char *)seed;
    size_t received = 0;
    while (received < sizeof(seed)) {
        ssize_t n = getrandom(out + received, sizeof(seed) - received, 0);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return HASH_SEED_ERROR;
        received += (size_t)n;
    }
    seeded = 1;
    return 0;
}

static unsigned byte_width(unsigned char c) {
    return c < 0x80 ? 1 : c < 0xe0 ? 2 : c < 0xf0 ? 3 : 4;
}

static const unsigned char *position(const IndexedRoot *root, uint64_t index) {
    if (index == root->points) return root->body + root->bytes;
    uint64_t chunk = index / 64;
    uint64_t offset = root->offset_width == 4 ? ((const uint32_t *)root->offsets)[chunk]
                                              : ((const uint64_t *)root->offsets)[chunk];
    const unsigned char *p = root->body + offset;
    for (uint64_t left = index % 64; left; --left) p += byte_width(*p);
    return p;
}

static DirectKey direct(const PyrKeyView *view) {
    if (!view->length) return (DirectKey){(const unsigned char *)"", 0, 0};
    if (view->kind == INDEXED) {
        const IndexedRoot *root = (const IndexedRoot *)view->data;
        const unsigned char *start = position(root, view->auxiliary);
        const unsigned char *end = position(root, view->auxiliary + view->length);
        return (DirectKey){start, (uint64_t)(end - start), 0};
    }
    if (view->kind == UTF8 || view->kind == ASCII) {
        return (DirectKey){view->data, view->auxiliary, 0};
    }
    return (DirectKey){view->data, view->length, (unsigned)view->kind};
}

static DirectKey stored(const PyrStoredStringEntry *row) {
    return (DirectKey){row->data, row->extent >> 3, (unsigned)(row->extent & 7)};
}

static size_t direct_bytes(DirectKey key) {
    return (size_t)key.count * (key.width ? key.width : 1);
}

static uint32_t point(const unsigned char **cursor, unsigned width) {
    const unsigned char *data = *cursor;
    uint32_t value = 0;
    if (width) {
        for (unsigned i = 0; i < width; ++i) value |= (uint32_t)data[i] << (8 * i);
    } else {
        width = byte_width(*data);
        value = width == 1 ? *data : *data & (0x7fu >> width);
        for (unsigned i = 1; i < width; ++i) value = (value << 6) | (data[i] & 63);
    }
    *cursor += width;
    return value;
}

static unsigned encode(uint32_t cp, unsigned char *out) {
    if (cp <= 0x7f) {
        out[0] = (unsigned char)cp;
        return 1;
    }
    unsigned width = cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
    for (unsigned i = width - 1; i; --i) {
        out[i] = (unsigned char)(0x80 | (cp & 63));
        cp >>= 6;
    }
    out[0] = (unsigned char)((0xffu << (8 - width)) | cp);
    return width;
}

static __attribute__((noinline)) uint64_t hash_fixed(DirectKey key) {
    PyrSipHash h = pyr_sip_new(seed[0], seed[1]);
    const unsigned char *p = key.data;
    unsigned char buffer[64];
    size_t used = 0;
    for (uint64_t i = 0; i < key.count; ++i) {
        used += encode(point(&p, key.width), buffer + used);
        if (used > sizeof(buffer) - 4) {
            pyr_sip_write(&h, buffer, used);
            used = 0;
        }
    }
    pyr_sip_write(&h, buffer, used);
    return pyr_sip_finish(&h);
}

static uint64_t hash(DirectKey key) {
    if (key.width) return hash_fixed(key);
    PyrSipHash h = pyr_sip_new(seed[0], seed[1]);
    const unsigned char *data = key.data;
    size_t remaining = (size_t)key.count;
    h.bytes = key.count;
    // The native target is little-endian. Copies here allow unaligned views.
    while (remaining >= 8) {
        uint64_t word;
        memcpy(&word, data, sizeof(word));
        pyr_sip_block(&h, word);
        data += 8;
        remaining -= 8;
    }
    if (remaining >= 4) {
        uint32_t word;
        memcpy(&word, data, sizeof(word));
        h.tail = word;
        data += 4;
    }
    unsigned shift = (remaining & 4) * 8;
    if (remaining & 2) {
        uint16_t word;
        memcpy(&word, data, sizeof(word));
        h.tail |= (uint64_t)word << shift;
        data += 2;
        shift += 16;
    }
    if (remaining & 1) h.tail |= (uint64_t)*data << shift;
    return pyr_sip_finish(&h);
}

#ifndef PYR_STRDICT_NO_STATIC_HASH
typedef struct {
    const unsigned char *data;
    uint64_t extent;
    uint64_t hash;
} StaticHash;

/* Only the compiler's proven static views can enter this cache. A table owns
   neither the pointer nor this sidecar. Lookup never writes here, so a checked
   invariant lookup remains eligible for ordinary LLVM loop optimizations. */
static _Thread_local StaticHash static_hashes[STATIC_HASH_SLOTS];

static uint64_t hash_static(DirectKey key, int publish) {
    if (key.count > MAX_COUNT || direct_bytes(key) < STATIC_HASH_MIN_BYTES) return hash(key);
    uint64_t extent = key.count << 3 | key.width;
    uintptr_t address = (uintptr_t)key.data;
    size_t slot = (address ^ (address >> 7) ^ extent ^ (extent >> 7)) & (STATIC_HASH_SLOTS - 1);
    StaticHash *entry = &static_hashes[slot];
    if (entry->data == key.data && entry->extent == extent) return entry->hash;
    uint64_t code = hash(key);
    if (publish) *entry = (StaticHash){key.data, extent, code};
    return code;
}
#else
static uint64_t hash_static(DirectKey key, int publish) {
    (void)publish;
    return hash(key);
}
#endif

static int ascii_bytes(const unsigned char *data, uint64_t count) {
    while (count >= 8) {
        uint64_t word;
        memcpy(&word, data, sizeof(word));
        if (word & UINT64_C(0x8080808080808080)) return 0;
        data += 8;
        count -= 8;
    }
    while (count--) if (*data++ & 0x80) return 0;
    return 1;
}

static __attribute__((noinline)) int equal_cross_width(DirectKey a, DirectKey b) {
    // When both operands have fixed-width elements these counts are code points.
    if (a.width && b.width && a.count != b.count) return 0;
    if (!a.width || !b.width) {
        DirectKey utf8 = !a.width ? a : b;
        DirectKey fixed = !a.width ? b : a;
        if (utf8.count < fixed.count ||
            utf8.count / 4 + (utf8.count % 4 != 0) > fixed.count) return 0;
        if (fixed.width == 1 && utf8.count == fixed.count) {
            // Equal values of these lengths can contain only ASCII. Equal raw
            // bytes alone would also match a sequence of Latin-1 high bytes.
            return !memcmp(utf8.data, fixed.data, (size_t)utf8.count)
                && ascii_bytes(utf8.data, utf8.count);
        }
#ifdef PYR_STRDICT_REFERENCE_VALUES
        if (fixed.width == 1) {
            const unsigned char *cursor = utf8.data, *end = cursor + utf8.count;
            for (uint64_t i = 0; i < fixed.count; ++i) {
                unsigned cp = fixed.data[i];
                if (cursor == end) return 0;
                if (cp < 0x80) {
                    if (*cursor++ != cp) return 0;
                } else {
                    if (end - cursor < 2 || cursor[0] != (0xc0 | (cp >> 6)) ||
                        cursor[1] != (0x80 | (cp & 63))) return 0;
                    cursor += 2;
                }
            }
            return cursor == end;
        }
#endif
    }
    const unsigned char *p = a.data, *q = b.data;
    const unsigned char *end = p + direct_bytes(a), *last = q + direct_bytes(b);
    while (p != end && q != last) {
        if (point(&p, a.width) != point(&q, b.width)) return 0;
    }
    return p == end && q == last;
}

static int equal(DirectKey a, DirectKey b) {
    if (a.width != b.width) {
#ifdef PYR_STRDICT_REFERENCE_VALUES
        if ((a.width | b.width) == 1) {
            DirectKey latin = a.width ? a : b;
            DirectKey utf8 = a.width ? b : a;
            if (latin.count == 1) {
                unsigned cp = latin.data[0];
                if (cp < 0x80) return utf8.count == 1 && utf8.data[0] == cp;
                return utf8.count == 2 && utf8.data[0] == (0xc0 | (cp >> 6)) &&
                    utf8.data[1] == (0x80 | (cp & 63));
            }
        }
#endif
        return equal_cross_width(a, b);
    }
    if (a.count != b.count) return 0;
    if (a.data == b.data) return 1;
    size_t size = direct_bytes(a);
    if (size == 4) {
        uint32_t left, right;
        memcpy(&left, a.data, sizeof(left));
        memcpy(&right, b.data, sizeof(right));
        return left == right;
    }
    return !memcmp(a.data, b.data, size);
}

static size_t bit_bytes(uint64_t n) { return (size_t)((n + 7) / 8); }
static uint64_t limit(uint64_t capacity) { return capacity - capacity / 4; }
static int live_at(const PyrStringDict *dict, uint64_t row) {
    return (dict->live[row / 8] >> (row % 8)) & 1;
}
static void mark(PyrStringDict *dict, uint64_t row) {
    dict->live[row / 8] |= (unsigned char)(1u << (row % 8));
}

#ifdef PYR_STRDICT_REFERENCE_VALUES
static uint64_t next_live(const PyrStringDict *dict, uint64_t row) {
    while (row < dict->entry_len) {
        unsigned byte = dict->live[row / 8] >> (row % 8);
        if (byte) return row + (unsigned)__builtin_ctz(byte);
        row = (row | 7) + 1;
    }
    return dict->entry_len;
}

#ifndef PYR_STRREFDICT_COPY_COMPACTION
static int trim_dead_tail(PyrStringDict *dict) {
    const uint64_t bytes = dict->len / 8;
    for (uint64_t i = 0; i < bytes; ++i) {
        if (dict->live[i] != 0xff) return 0;
    }
    unsigned bits = (unsigned)(dict->len % 8);
    if (bits) {
        unsigned mask = (1u << bits) - 1;
        if ((dict->live[bytes] & mask) != mask) return 0;
    }
    // Every live row is in the prefix, so all existing bucket indices still
    // identify the same rows. In particular the saved insertion bucket is valid.
    COUNT(compactions, 1);
    COUNT(scanned_rows, dict->len);
    COUNT(live_on_compaction, dict->len);
    COUNT(dead_on_compaction, dict->entry_len - dict->len);
    dict->entry_len = dict->len;
    return 1;
}
#endif
#endif

static size_t aligned_cache_offset(uint64_t rows) {
    return (bit_bytes(rows) + 1 + 7) & ~(size_t)7;
}

/* A one-byte trailer describes the optional aligned array in the row allocation.
 * No pointers or flags are added to the public view, dictionary, or row layout. */
static uint64_t *cached_hashes(const PyrStringDict *dict) {
    if (!dict->live || !dict->live[bit_bytes(dict->entry_cap)]) return NULL;
    return (uint64_t *)(dict->live + aligned_cache_offset(dict->entry_cap));
}

static int should_cache(const PyrStringDict *dict) {
    if (PYR_STRDICT_CACHE_MODE != 1) return PYR_STRDICT_CACHE_MODE == 2;
    if (cached_hashes(dict)) return 1;
    if (dict->len < 64) return 0;
    unsigned sampled = 0, lengthy = 0;
    for (uint64_t row = dict->entry_len, left = 16; row && left && sampled < 8; --left) {
        if (!live_at(dict, --row)) continue;
        ++sampled;
        lengthy += direct_bytes(stored(&dict->entries[row])) >= sizeof(uint64_t);
    }
    return sampled >= 4 && lengthy * 2 >= sampled;
}

static unsigned char *bucket_fingerprints(const PyrStringDict *dict) {
    if (dict->bucket_cap < PYR_STRDICT_FINGERPRINT_MIN) return NULL;
    return (unsigned char *)(dict->buckets + dict->bucket_cap);
}

static unsigned char fingerprint(uint64_t code) { return (unsigned char)(code >> 56); }

static Search search(const PyrStringDict *dict, DirectKey key, uint64_t hash_code) {
    if (!dict->bucket_cap) return (Search){0, -1};
    size_t mask = (size_t)dict->bucket_cap - 1;
    size_t i = (size_t)hash_code & mask;
    if (!dict->buckets[i]) {
        COUNT(probes, 1);
        return (Search){i, -1};
    }
    size_t stride = (size_t)((hash_code >> 32) | 1) & mask;
    size_t tombstone = SIZE_MAX;
    const unsigned char *fingerprints = bucket_fingerprints(dict);
    const uint64_t *hashes = cached_hashes(dict);
    for (uint64_t attempts = 0; attempts < dict->bucket_cap; ++attempts, i = (i + stride) & mask) {
        uint32_t tag = dict->buckets[i];
        COUNT(probes, 1);
        if (!tag) return (Search){tombstone == SIZE_MAX ? i : tombstone, -1};
        if (tag == TOMBSTONE) {
            COUNT(tombstones, 1);
            if (tombstone == SIZE_MAX) tombstone = i;
        } else if ((!fingerprints || fingerprints[i] == fingerprint(hash_code))
                   && (!hashes || hashes[tag - 1] == hash_code)
                   && equal(stored(&dict->entries[tag - 1]), key)) {
            return (Search){i, tag - 1};
        }
    }
    return (Search){tombstone, -1};
}

#ifdef PYR_STRDICT_RECORD_VALUES
static inline DirectKey record_key_parts(const unsigned char *data, uint64_t points,
                                          uint64_t kind, uint64_t auxiliary) {
    if (!points) return (DirectKey){(const unsigned char *)"", 0, 0};
    if (kind == INDEXED) {
        const IndexedRoot *root = (const IndexedRoot *)data;
        const unsigned char *start = position(root, auxiliary);
        const unsigned char *end = position(root, auxiliary + points);
        return (DirectKey){start, (uint64_t)(end - start), 0};
    }
    if (kind == ASCII || kind == UTF8) return (DirectKey){data, auxiliary, 0};
    return (DirectKey){data, points, (unsigned)kind};
}

static inline int64_t find_record_row(const PyrStringDict *dict, DirectKey key, uint64_t code) {
    const size_t capacity = dict->bucket_cap;
    if (!capacity) return -1;
    const size_t mask = capacity - 1;
    size_t bucket = (size_t)code & mask;
    uint32_t tag = dict->buckets[bucket];
    if (!tag) return -1;
    // For short same-representation keys a complete comparison is cheaper
    // than checking both sidecars. Four-byte loads stay within each view.
    if (!key.width && key.count >= 4 && key.count <= 8 && tag != TOMBSTONE) {
        const PyrStoredStringEntry *row = &dict->entries[tag - 1];
        if (row->extent == (key.count << 3)) {
            uint32_t left, right;
            memcpy(&left, row->data, sizeof(left));
            memcpy(&right, key.data, sizeof(right));
            if (left == right) {
                memcpy(&left, row->data + key.count - sizeof(left), sizeof(left));
                memcpy(&right, key.data + key.count - sizeof(right), sizeof(right));
                if (left == right) return tag - 1;
            }
        }
    }
    // Read-only probes never need to remember an insertion position. The
    // general comparison still handles tombstones and mixed representations.
    const unsigned char *fingerprints = bucket_fingerprints(dict);
    const uint64_t *hashes = cached_hashes(dict);
    const size_t stride = (size_t)((code >> 32) | 1) & mask;
    for (size_t remaining = capacity; remaining && tag; --remaining) {
        if (tag != TOMBSTONE && (!fingerprints || fingerprints[bucket] == fingerprint(code))
            && (!hashes || hashes[tag - 1] == code) && equal(stored(&dict->entries[tag - 1]), key)) {
            return tag - 1;
        }
        bucket = (bucket + stride) & mask;
        tag = dict->buckets[bucket];
    }
    return -1;
}
#endif

static size_t empty_bucket(const PyrStringDict *dict, uint64_t code) {
    size_t mask = (size_t)dict->bucket_cap - 1;
    size_t i = (size_t)code & mask;
    size_t stride = (size_t)((code >> 32) | 1) & mask;
    while (dict->buckets[i]) {
        COUNT(vacant_probes, 1);
        i = (i + stride) & mask;
    }
    COUNT(vacant_probes, 1);
    return i;
}

static void restore_bucket(PyrStringDict *dict, uint64_t row) {
    const uint64_t *hashes = cached_hashes(dict);
    COUNT(rebuild_cache_hits, hashes != NULL);
    COUNT(rebuild_hashes, hashes == NULL);
    uint64_t code = hashes ? hashes[row] : hash(stored(&dict->entries[row]));
    size_t bucket = empty_bucket(dict, code);
    dict->buckets[bucket] = (uint32_t)(row + 1);
    unsigned char *fingerprints = bucket_fingerprints(dict);
    if (fingerprints) fingerprints[bucket] = fingerprint(code);
}

#if defined(PYR_STRDICT_REFERENCE_VALUES) && !defined(PYR_STRREFDICT_COPY_COMPACTION)
static void repack_in_place(PyrStringDict *dict, int compact) {
    if (compact) {
        COUNT(compactions, 1);
        COUNT(scanned_rows, dict->entry_len);
        COUNT(live_on_compaction, dict->len);
        COUNT(dead_on_compaction, dict->entry_len - dict->len);
        uint64_t write = 0;
        uint64_t *hashes = cached_hashes(dict);
        for (uint64_t read = next_live(dict, 0); read < dict->entry_len;
             read = next_live(dict, read + 1), ++write) {
            if (write != read) {
                dict->entries[write] = dict->entries[read];
                if (hashes) hashes[write] = hashes[read];
                COUNT(moved_rows, 1);
                COUNT(moved_bytes, sizeof(*dict->entries));
            }
        }
        dict->entry_len = write;
        memset(dict->live, 0, bit_bytes(dict->entry_cap));
        memset(dict->live, 0xff, write / 8);
        if (write % 8) dict->live[write / 8] = (unsigned char)((1u << (write % 8)) - 1);
    }
    size_t bucket_bytes = sizeof(*dict->buckets) + (bucket_fingerprints(dict) != NULL);
    memset(dict->buckets, 0, (size_t)dict->bucket_cap * bucket_bytes);
    dict->bucket_used = dict->len;
    for (uint64_t row = next_live(dict, 0); row < dict->entry_len; row = next_live(dict, row + 1))
        restore_bucket(dict, row);
}
#endif

static int reserve(PyrStringDict *dict, uint64_t additional, int compact, int rehash) {
    uint64_t used = compact ? dict->len : dict->entry_len;
    if (additional > MAX_ROWS - used) return DICT_SIZE;
    uint64_t rows = dict->entry_cap ? dict->entry_cap : 4;
    while (rows < used + additional) rows = rows <= MAX_ROWS / 2 ? rows * 2 : MAX_ROWS;
    if (rows > ((uint64_t)PTRDIFF_MAX - bit_bytes(rows) - 1) / sizeof(PyrStoredStringEntry)) return DICT_SIZE;
    uint64_t buckets = dict->bucket_cap ? dict->bucket_cap : 8;
    while (limit(buckets) < dict->len + additional) {
        if (buckets > (uint64_t)PTRDIFF_MAX / 8) return DICT_SIZE;
        buckets *= 2;
    }
#if defined(PYR_STRDICT_REFERENCE_VALUES) && !defined(PYR_STRREFDICT_COPY_COMPACTION)
    // Every operation after this check is infallible. Moving forward preserves
    // insertion order, and the original bitmap stays intact until the last move.
    if ((compact || rehash) && rows == dict->entry_cap && buckets == dict->bucket_cap) {
        repack_in_place(dict, compact);
        return 0;
    }
#endif
    PyrStringDict next = *dict;
    int replace_entries = compact || rows != dict->entry_cap;
    int replace_buckets = compact || rehash || buckets != dict->bucket_cap;
    if (replace_entries) {
        size_t n = (size_t)rows * sizeof(*next.entries);
        size_t bitmap = bit_bytes(rows);
        size_t offset = aligned_cache_offset(rows);
        int want_cache = should_cache(dict)
            && rows <= ((uint64_t)PTRDIFF_MAX - offset) / (sizeof(*next.entries) + sizeof(uint64_t));
        next.entries = want_cache ? malloc(n + offset + rows * sizeof(uint64_t)) : NULL;
        COUNT(scratch_allocations, want_cache != 0);
        int has_cache = next.entries != NULL;
        if (!next.entries) next.entries = malloc(n + bitmap + 1);
        COUNT(scratch_allocations, !has_cache);
        if (!next.entries) return MEMORY_ERROR;
        next.live = (unsigned char *)next.entries + n;
        memset(next.live, 0, bitmap);
        next.live[bitmap] = (unsigned char)has_cache;
        next.entry_cap = rows;
        const uint64_t *previous_hashes = cached_hashes(dict);
        uint64_t *next_hashes = cached_hashes(&next);
        if (compact) {
            COUNT(compactions, 1);
            COUNT(scanned_rows, dict->entry_len);
            COUNT(live_on_compaction, dict->len);
            COUNT(dead_on_compaction, dict->entry_len - dict->len);
            COUNT(moved_rows, dict->len);
            COUNT(moved_bytes, dict->len * sizeof(*dict->entries));
            next.entry_len = 0;
#ifdef PYR_STRDICT_REFERENCE_VALUES
            for (uint64_t i = next_live(dict, 0); i < dict->entry_len; i = next_live(dict, i + 1)) {
                next.entries[next.entry_len] = dict->entries[i];
                if (next_hashes) next_hashes[next.entry_len] = previous_hashes
                    ? previous_hashes[i] : hash(stored(&dict->entries[i]));
                mark(&next, next.entry_len++);
            }
#else
            for (uint64_t i = 0; i < dict->entry_len; ++i) {
                if (live_at(dict, i)) {
                    next.entries[next.entry_len] = dict->entries[i];
                    if (next_hashes) next_hashes[next.entry_len] = previous_hashes
                        ? previous_hashes[i] : hash(stored(&dict->entries[i]));
                    mark(&next, next.entry_len++);
                }
            }
#endif
        } else if (dict->entry_len) {
            COUNT(moved_rows, dict->entry_len);
            COUNT(moved_bytes, dict->entry_len * sizeof(*dict->entries));
            memcpy(next.entries, dict->entries, dict->entry_len * sizeof(*next.entries));
            memcpy(next.live, dict->live, bit_bytes(dict->entry_len));
            if (next_hashes) {
                if (previous_hashes) {
                    memcpy(next_hashes, previous_hashes, dict->entry_len * sizeof(*next_hashes));
                } else {
                    for (uint64_t i = 0; i < dict->entry_len; ++i) {
                        next_hashes[i] = live_at(dict, i) ? hash(stored(&dict->entries[i])) : 0;
                    }
                }
            }
        }
    }
    if (replace_buckets) {
        size_t bucket_bytes = sizeof(*next.buckets) + (buckets >= PYR_STRDICT_FINGERPRINT_MIN);
        next.buckets = calloc((size_t)buckets, bucket_bytes);
        COUNT(scratch_allocations, 1);
        if (!next.buckets) {
            if (replace_entries) free(next.entries);
            return MEMORY_ERROR;
        }
        next.bucket_cap = buckets;
        next.bucket_used = next.len;
        for (uint64_t i = 0; i < next.entry_len; ++i) {
            if (live_at(&next, i)) restore_bucket(&next, i);
        }
    }
    /* Prepared rows have no drop rights until publication. */
    PyrStringDict old = *dict;
    *dict = next;
    if (replace_entries) free(old.entries);
    if (replace_buckets) free(old.buckets);
    return 0;
}

int pyr_native_strdict_new(PyrStringDict **out, uint64_t capacity, uint64_t shared) {
    *out = NULL;
    int status = seed_once();
    if (status) return status;
    void *allocation = malloc(shared ? sizeof(SharedStringDict) : sizeof(PyrStringDict));
    COUNT(descriptor_allocations, 1);
    if (!allocation) return MEMORY_ERROR;
    PyrStringDict *dict = allocation;
    if (shared) {
        SharedStringDict *owner = allocation;
        owner->refs = 1;
        dict = &owner->dict;
    }
    *dict = (PyrStringDict){0};
    status = capacity ? reserve(dict, capacity, 0, 0) : 0;
    if (status) {
        free(allocation);
        return status;
    }
    *out = dict;
    return 0;
}

static void drop_storage(PyrStringDict *dict PYR_STRDICT_MODE_PARAMETER) {
    for (uint64_t i = 0; i < dict->entry_len; ++i) {
#ifdef PYR_STRDICT_REFERENCE_VALUES
        if (live_at(dict, i)) {
            if (dict->entries[i].value.owner) pyr_native_ref_owner_drop(dict->entries[i].value.owner);
            if (dict->entries[i].owner) free(dict->entries[i].owner);
        }
#elif defined(PYR_STRDICT_RECORD_VALUES)
        if (live_at(dict, i)) {
            pyr_record_slot_drop(dict->entries[i].value, mode);
            if (dict->entries[i].owner) free(dict->entries[i].owner);
        }
#else
        if (live_at(dict, i) && dict->entries[i].owner) free(dict->entries[i].owner);
#endif
    }
    free(dict->entries);
    free(dict->buckets);
}

void pyr_native_strdict_drop(PyrStringDict *dict PYR_STRDICT_MODE_PARAMETER) {
    if (!dict) return;
    drop_storage(dict PYR_STRDICT_MODE_ARGUMENT);
    free(dict);
}

static SharedStringDict *shared_header(PyrStringDict *dict) {
    return (SharedStringDict *)((unsigned char *)dict - offsetof(SharedStringDict, dict));
}

void pyr_native_strdict_retain(PyrStringDict *dict) {
    if (dict) ++shared_header(dict)->refs;
}

void pyr_native_strdict_release(PyrStringDict *dict PYR_STRDICT_MODE_PARAMETER) {
    if (!dict) return;
    SharedStringDict *shared = shared_header(dict);
    if (--shared->refs == 0) {
        drop_storage(dict PYR_STRDICT_MODE_ARGUMENT);
        free(shared);
    }
}

int64_t pyr_native_strdict_find(const PyrStringDict *dict, const PyrKeyView *view) {
    if (!dict->len) return -1;
    DirectKey key = direct(view);
#ifdef PYR_STRDICT_REFERENCE_VALUES
    // A single allocated, live row is the entire search space.
    if (dict->entry_len == 1) return equal(stored(&dict->entries[0]), key) ? 0 : -1;
#endif
#ifdef PYR_STRDICT_RECORD_VALUES
    return find_record_row(dict, key, hash(key));
#else
    return search(dict, key, hash(key)).row;
#endif
}

int64_t pyr_native_strdict_find_parts(const PyrStringDict *dict, const unsigned char *data,
                                    uint64_t points, uint64_t kind, uint64_t auxiliary) {
#ifdef PYR_STRDICT_RECORD_VALUES
    if (!dict->len) return -1;
    const DirectKey key = record_key_parts(data, points, kind, auxiliary);
    return find_record_row(dict, key, hash(key));
#else
    PyrKeyView view = {data, points, kind, auxiliary, NULL};
    return pyr_native_strdict_find(dict, &view);
#endif
}

int64_t pyr_native_strdict_find_static_parts(const PyrStringDict *dict, const unsigned char *data,
                                            uint64_t points, uint64_t kind, uint64_t auxiliary) {
    if (!dict->len) return -1;
    PyrKeyView view = {data, points, kind, auxiliary, NULL};
    DirectKey key = direct(&view);
#ifdef PYR_STRDICT_REFERENCE_VALUES
    if (dict->entry_len == 1) return equal(stored(&dict->entries[0]), key) ? 0 : -1;
#endif
#ifdef PYR_STRDICT_RECORD_VALUES
    return find_record_row(dict, key, hash_static(key, 0));
#else
    return search(dict, key, hash_static(key, 0)).row;
#endif
}

#ifdef PYR_STRDICT_REFERENCE_VALUES
int64_t pyr_native_strrefdict_find_static_window(const PyrStringDict *dict,
        const unsigned char *data, uint64_t points, uint64_t kind, uint64_t auxiliary) {
    if (!dict->len) return -1;
    PyrKeyView view = {data, points, kind, auxiliary, NULL};
    DirectKey key = direct(&view);
    if (dict->entry_len == 1) return equal(stored(&dict->entries[0]), key) ? 0 : -1;
    return search(dict, key, hash_static(key, 1)).row;
}
#endif

static __attribute__((noinline)) int insert_absent(PyrStringDict *dict, DirectKey key,
        uint64_t code, size_t bucket, PyrStringDictValue value, uint64_t static_key, void **move) {
    void *owner = NULL;
    int moving = move && *move && key.count;
    if (moving) {
        owner = *move;
    } else if (!static_key && key.count) {
        size_t bytes = direct_bytes(key);
        owner = malloc(bytes);
        if (!owner) return MEMORY_ERROR;
        memcpy(owner, key.data, bytes);
        key.data = owner;
    }
    uint64_t dead = dict->entry_len - dict->len;
    int compact = dead && (dict->entry_len == MAX_ROWS || (dead >= 32 && dead >= dict->len));
    int rehash = !dict->bucket_cap || bucket == SIZE_MAX || dict->len >= limit(dict->bucket_cap)
        || (!dict->buckets[bucket] && dict->bucket_used >= limit(dict->bucket_cap));
#if defined(PYR_STRDICT_REFERENCE_VALUES) && !defined(PYR_STRREFDICT_COPY_COMPACTION)
    if (compact && !rehash && trim_dead_tail(dict)) compact = 0;
#endif
    if (compact || rehash || dict->entry_len == dict->entry_cap) {
        int status = reserve(dict, 1, compact, rehash);
        if (status) {
            if (!moving) free(owner);
            return status;
        }
        // Rebuilding preserves the key set and clears tombstones. The earlier
        // lookup already ruled out equality, so find only a vacant bucket.
        if (compact || rehash) bucket = empty_bucket(dict, code);
    }
    uint64_t row = dict->entry_len;
    dict->entries[row] = (PyrStoredStringEntry){key.data, (key.count << 3) | key.width, owner, value};
    uint64_t *hashes = cached_hashes(dict);
    if (hashes) hashes[row] = code;
    if (moving) *move = NULL;
    mark(dict, row);
    dict->bucket_used += !dict->buckets[bucket];
    dict->buckets[bucket] = (uint32_t)(row + 1);
    unsigned char *fingerprints = bucket_fingerprints(dict);
    if (fingerprints) fingerprints[bucket] = fingerprint(code);
    ++dict->entry_len;
    ++dict->len;
    return 0;
}

#ifdef PYR_STRDICT_REFERENCE_VALUES
static int move_value(const PyrKeyView *value, void **source) {
    return source && value->length && value->owner && *source == value->owner;
}

static int prepare_value(PyrKeyView *out, const PyrKeyView *value,
                         int program_static, int moving) {
    if (moving || program_static) {
        *out = *value;
        if (!moving) out->owner = NULL;
        return 0;
    }
    return pyr_native_ref_acquire_storage(out, value, 0);
}

static int prepare_stored_value(PyrStringDictValue *out, const PyrKeyView *value,
                                int program_static, int moving) {
#ifdef PYR_STRDICT_PACKED_VALUES
    COUNT(encodes, 1);
    PyrKeyView view;
    int status = prepare_value(&view, value, program_static, moving);
    if (status) return status;
    if (view.kind >= (UINT64_C(1) << 5) || view.length >= (UINT64_C(1) << 29)
        || view.auxiliary >= (UINT64_C(1) << 30)) {
        if (!moving && view.owner) pyr_native_ref_owner_drop(view.owner);
        return DICT_SIZE;
    }
    *out = (PyrStringDictValue){view.data, view.owner,
        view.kind | (view.length << 5) | (view.auxiliary << 34)};
    return 0;
#else
    return prepare_value(out, value, program_static, moving);
#endif
}

int pyr_native_strrefdict_replace(PyrStringDict *dict, uint64_t index, const PyrKeyView *value,
                                 uint64_t static_value, void **value_move) {
    PyrStringDictValue prepared;
    int moving = move_value(value, value_move);
    int status = prepare_stored_value(&prepared, value, static_value != 0, moving);
    if (status) return status;
    void *previous = dict->entries[index].value.owner;
    dict->entries[index].value = prepared;
    if (moving) *value_move = NULL;
    if (previous) pyr_native_ref_owner_drop(previous);
    return 0;
}

int pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *view, const PyrKeyView *value,
                          uint64_t static_key, uint64_t static_value,
                          void **key_move, void **value_move) {
    DirectKey key = direct(view);
    if (key.count > MAX_COUNT) return DICT_SIZE;
    uint64_t code = static_key == PYR_STRDICT_PROGRAM_STATIC ? hash_static(key, 1) : hash(key);
    Search found = search(dict, key, code);
    if (found.row >= 0) {
        return pyr_native_strrefdict_replace(dict, (uint64_t)found.row, value, static_value, value_move);
    }
    PyrStringDictValue prepared;
    int moving = move_value(value, value_move);
    int status = prepare_stored_value(&prepared, value, static_value != 0, moving);
    if (status) return status;
    // An untagged key owner can be moved independently. If both operands use
    // the same slot, leave it to the value and copy the key.
    if ((moving && key_move == value_move) || !move_value(view, key_move)
        || pyr_shared_string_root(view->owner)) {
        key_move = NULL;
    }
    status = insert_absent(dict, key, code, found.bucket, prepared, static_key, key_move);
    if (moving) {
        if (!status) *value_move = NULL;
    } else if (status && prepared.owner) {
        pyr_native_ref_owner_drop(prepared.owner);
    }
    return status;
}

int pyr_native_strrefdict_value(PyrKeyView *out, const PyrStringDict *dict,
                               uint64_t index, uint64_t borrow) {
#ifdef PYR_STRDICT_PACKED_VALUES
    COUNT(decodes, 1);
    PyrStringDictValue stored = dict->entries[index].value;
    PyrKeyView unpacked = {stored.data, (stored.shape >> 5) & ((UINT64_C(1) << 29) - 1),
                           stored.shape & 31, stored.shape >> 34, stored.owner};
    const PyrKeyView *stored_value = &unpacked;
#else
    const PyrKeyView *stored_value = &dict->entries[index].value;
#endif
    *out = (PyrKeyView){0};
    if (borrow || !stored_value->owner) {
        *out = *stored_value;
        out->owner = NULL;
        return 0;
    }
    return pyr_native_ref_acquire(out, stored_value, 0);
}
#else
#ifdef PYR_STRDICT_RECORD_VALUES
int pyr_native_strrecord_dict_replace(PyrStringDict *dict, uint64_t index, void *value,
                                      unsigned mode, void **value_move) {
    void *previous = dict->entries[index].value;
    if (previous == value) return 0;
    if (!pyr_record_slot_prepare(value, mode, value_move)) return DICT_SIZE;
    dict->entries[index].value = value;
    pyr_record_slot_commit(mode, value_move);
    pyr_record_slot_drop(previous, mode);
    return 0;
}
#endif

int pyr_native_strdict_set(PyrStringDict *dict, const PyrKeyView *view, PyrStringDictValue value,
                          uint64_t static_key, void **move PYR_STRDICT_MODE_PARAMETER PYR_STRDICT_TRANSFER_PARAMETER) {
    DirectKey key = direct(view);
    if (key.count > MAX_COUNT) return DICT_SIZE;
    uint64_t code = static_key == PYR_STRDICT_PROGRAM_STATIC ? hash_static(key, 1) : hash(key);
    Search found = search(dict, key, code);
    if (found.row >= 0) {
#ifdef PYR_STRDICT_RECORD_VALUES
        return pyr_native_strrecord_dict_replace(dict, (uint64_t)found.row, value, mode, value_move);
#else
        dict->entries[found.row].value = value;
        return 0;
#endif
    }
#ifdef PYR_STRDICT_RECORD_VALUES
    if (!pyr_record_slot_prepare(value, mode, value_move)) return DICT_SIZE;
    int status = insert_absent(dict, key, code, found.bucket, value, static_key, move);
    if (status) pyr_record_slot_abort(value, mode, value_move);
    else pyr_record_slot_commit(mode, value_move);
    return status;
#else
    return insert_absent(dict, key, code, found.bucket, value, static_key, move);
#endif
}
#endif

#ifdef PYR_STRDICT_REFERENCE_VALUES
static int delete_found(PyrStringDict *dict, Search found) {
#else
int pyr_native_strdict_delete(PyrStringDict *dict, const PyrKeyView *view PYR_STRDICT_MODE_PARAMETER) {
    if (!dict->len) return STRING_KEY_ERROR;
    DirectKey key = direct(view);
    Search found = search(dict, key, hash(key));
#endif
    if (found.row < 0) return STRING_KEY_ERROR;
    uint64_t row = (uint64_t)found.row;
    dict->live[row / 8] &= (unsigned char)~(1u << (row % 8));
    dict->buckets[found.bucket] = TOMBSTONE;
    --dict->len;
#ifdef PYR_STRDICT_REFERENCE_VALUES
    // The tombstone retains probe continuity. An unused last row can be
    // appended to immediately without changing any surviving row's index.
#ifndef PYR_STRREFDICT_COPY_COMPACTION
    if (row + 1 == dict->entry_len) {
        --dict->entry_len;
        COUNT(tail_deletions, 1);
    }
#endif
    if (dict->entries[row].value.owner) pyr_native_ref_owner_drop(dict->entries[row].value.owner);
    if (dict->entries[row].owner) free(dict->entries[row].owner);
#else
#ifdef PYR_STRDICT_RECORD_VALUES
    pyr_record_slot_drop(dict->entries[row].value, mode);
#endif
    free(dict->entries[row].owner);
#endif
    return 0;
}

#ifdef PYR_STRDICT_REFERENCE_VALUES
int pyr_native_strdict_delete(PyrStringDict *dict, const PyrKeyView *view) {
    if (!dict->len) return STRING_KEY_ERROR;
    DirectKey key = direct(view);
    return delete_found(dict, search(dict, key, hash(key)));
}

int pyr_native_strrefdict_delete_static(PyrStringDict *dict, const PyrKeyView *view) {
    if (!dict->len) return STRING_KEY_ERROR;
    DirectKey key = direct(view);
    return delete_found(dict, search(dict, key, hash_static(key, 0)));
}

#ifdef PYR_STRDICT_PACKED_VALUES
/* A verified adjacent insertion of the same static ASCII key can reuse the
   last row. Status -1 means both statements completed. All other results are
   those of ordinary deletion, including a missing-key failure. */
int pyr_native_strrefdict_reinsert_tail(PyrStringDict *dict, const unsigned char *data,
        uint64_t length, const unsigned char *value, uint64_t shape) {
    if (!dict->len) return STRING_KEY_ERROR;
    DirectKey key = {data, length, 0};
    Search found = search(dict, key, hash_static(key, 0));
    if (found.row < 0 || (uint64_t)found.row + 1 != dict->entry_len)
        return delete_found(dict, found);
    PyrStoredStringEntry *row = &dict->entries[found.row];
    if (row->owner || row->value.owner) return delete_found(dict, found);
    row->data = data;
    row->extent = length << 3;
    row->value.data = value;
    row->value.shape = shape;
    COUNT(reinsert_tail_hits, 1);
    return -1;
}
#endif
#endif

#ifdef PYR_STRDICT_RECORD_VALUES
int pyr_native_strrecord_dict_replace_take(PyrStringDict *dict, uint64_t row, void *value, void **removed) {
    *removed = NULL;
    void *previous = dict->entries[row].value;
    if (previous == value) return 0;
    if (!pyr_record_slot_prepare(value, PYR_RECORD_SHARED, NULL)) return DICT_SIZE;
    dict->entries[row].value = value;
    *removed = previous;
    return 0;
}

int pyr_native_strrecord_dict_set_take(PyrStringDict *dict, const PyrKeyView *view, void *value,
                                      uint64_t static_key, void **move, void **removed) {
    *removed = NULL;
    DirectKey key = direct(view);
    if (key.count > MAX_COUNT) return DICT_SIZE;
    uint64_t code = static_key == PYR_STRDICT_PROGRAM_STATIC ? hash_static(key, 1) : hash(key);
    Search found = search(dict, key, code);
    if (found.row >= 0) return pyr_native_strrecord_dict_replace_take(dict, found.row, value, removed);
    if (!pyr_record_slot_prepare(value, PYR_RECORD_SHARED, NULL)) return DICT_SIZE;
    int status = insert_absent(dict, key, code, found.bucket, value, static_key, move);
    if (status) {
        --*pyr_record_owners(value);
        pyr_record_dict_event(PYR_RECORD_EVENT_RELEASE);
    }
    return status;
}

int pyr_native_strrecord_dict_delete_take(PyrStringDict *dict, const PyrKeyView *view, void **removed) {
    *removed = NULL;
    if (!dict->len) return STRING_KEY_ERROR;
    DirectKey key = direct(view);
    Search found = search(dict, key, hash(key));
    if (found.row < 0) return STRING_KEY_ERROR;
    uint64_t row = (uint64_t)found.row;
    dict->live[row / 8] &= (unsigned char)~(1u << (row % 8));
    dict->buckets[found.bucket] = TOMBSTONE;
    --dict->len;
    *removed = dict->entries[row].value;
    free(dict->entries[row].owner);
    return 0;
}
#endif

int64_t pyr_native_strdict_next(const PyrStringDict *dict, int64_t previous) {
#ifdef PYR_STRDICT_REFERENCE_VALUES
    uint64_t row = next_live(dict, (uint64_t)previous + 1);
    return row < dict->entry_len ? (int64_t)row : -1;
#else
    for (uint64_t row = (uint64_t)previous + 1; row < dict->entry_len; ++row) {
        if (live_at(dict, row)) return (int64_t)row;
    }
    return -1;
#endif
}

int pyr_native_strdict_key(PyrKeyView *out, const PyrStringDict *dict, uint64_t index) {
    const PyrStoredStringEntry *row = &dict->entries[index];
    DirectKey key = stored(row);
    size_t size = direct_bytes(key);
    uint64_t points = key.count;
    if (!key.width) {
        uint32_t short_bytes = UINT32_MAX;
        if (size == sizeof(short_bytes)) memcpy(&short_bytes, key.data, sizeof(short_bytes));
        if (short_bytes & UINT32_C(0x80808080)) {
            points = 0;
            for (size_t i = 0; i < size; ++i) points += (key.data[i] & 0xc0) != 0x80;
        }
    }
    void *clone = NULL;
    if (row->owner) {
        clone = malloc(size);
        if (!clone) {
            *out = (PyrKeyView){0};
            return MEMORY_ERROR;
        }
        memcpy(clone, key.data, size);
    }
    *out = (PyrKeyView){clone ? clone : key.data, points, key.width ? key.width : UTF8, size, clone};
    return 0;
}

void pyr_native_strdict_key_error(const char *file, unsigned line, PyrKeyView *view) {
    const DirectKey key = direct(view);
    const unsigned char *p = key.data, *end = p + direct_bytes(key);
    fprintf(stderr, "%s:%u: KeyError: '", file, line);
    while (p != end) {
        uint32_t cp = point(&p, key.width);
        if (cp == '\'' || cp == '\\') fprintf(stderr, "\\%c", (int)cp);
        else if (cp <= 31 || cp == 127) fprintf(stderr, "\\x%02x", cp);
        else {
            unsigned char buffer[4];
            size_t size = encode(cp, buffer);
            fwrite(buffer, 1, size, stderr);
        }
    }
    fputs("'\n", stderr);
#ifdef PYR_STRDICT_REFERENCE_VALUES
    pyr_native_ref_owner_drop(view->owner);
#else
    free(view->owner);
#endif
}
