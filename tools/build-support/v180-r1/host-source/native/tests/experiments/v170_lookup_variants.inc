/* Included after the unchanged record-table implementation in the study build. */
static inline DirectKey lookup_direct_parts(const unsigned char *data, uint64_t points,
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

static inline int64_t lookup_row_only(const PyrStringDict *dict, DirectKey key, uint64_t code) {
    const size_t capacity = dict->bucket_cap;
    if (!capacity) return -1;
    const size_t mask = capacity - 1;
    size_t bucket = (size_t)code & mask;
    uint32_t tag = dict->buckets[bucket];
    if (!tag) return -1;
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

static inline int equal_short_bytes(const unsigned char *a, const unsigned char *b, size_t length) {
    uint32_t left, right;
    memcpy(&left, a, sizeof(left));
    memcpy(&right, b, sizeof(right));
    if (left != right) return 0;
    memcpy(&left, a + length - sizeof(left), sizeof(left));
    memcpy(&right, b + length - sizeof(right), sizeof(right));
    return left == right;
}

static inline int64_t lookup_short_first(const PyrStringDict *dict, DirectKey key, uint64_t code) {
    if (!key.width && key.count >= 4 && key.count <= 8 && dict->bucket_cap) {
        uint32_t tag = dict->buckets[(size_t)code & (dict->bucket_cap - 1)];
        if (!tag) return -1;
        if (tag != TOMBSTONE) {
            const PyrStoredStringEntry *row = &dict->entries[tag - 1];
            if (row->extent == (key.count << 3) && equal_short_bytes(row->data, key.data, (size_t)key.count)) {
                return tag - 1;
            }
        }
    }
    return lookup_row_only(dict, key, code);
}

#ifdef PYR_V170_STUDY_RELINK
int64_t pyr_native_strrecord_dict_find_parts(const PyrStringDict *dict, const unsigned char *data,
                                           uint64_t points, uint64_t kind, uint64_t auxiliary) {
    if (!dict->len) return -1;
    const DirectKey key = lookup_direct_parts(data, points, kind, auxiliary);
    const uint64_t code = hash(key);
#if PYR_V170_STUDY_RELINK == 1
    return search(dict, key, code).row;
#elif PYR_V170_STUDY_RELINK == 2
    return lookup_row_only(dict, key, code);
#else
    return lookup_short_first(dict, key, code);
#endif
}
#endif
