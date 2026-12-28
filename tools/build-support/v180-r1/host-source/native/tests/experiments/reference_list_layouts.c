/* Independent direct UTF-8 layout probe. It is never linked into pyrustc. */
#define _POSIX_C_SOURCE 200809L
#include "../../src/backend/list_support.h"
#include <assert.h>
#include <inttypes.h>
#include <malloc.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct Root Root;
typedef struct {
    Root *root;
    size_t start, bytes, points;
} Range;

struct Root {
    size_t owners, bytes, points;
    const unsigned char *data;
#if SLOT_BYTES == 8
    Range whole;
#endif
    unsigned char body[];
};

#if SLOT_BYTES == 8
typedef const Range *Slot;
#elif SLOT_BYTES == 16
typedef struct {
    Root *root;
    uint32_t start;
    uint16_t bytes, points;
} Slot;
#elif SLOT_BYTES == 24
typedef struct {
    const unsigned char *data;
    Root *root;
    uint32_t bytes, points;
} Slot;
#elif SLOT_BYTES == 32
typedef struct {
    const unsigned char *data;
    Root *root;
    uint64_t bytes, points;
} Slot;
#elif SLOT_BYTES == 40
typedef struct {
    const unsigned char *data;
    uint64_t points, kind, bytes;
    Root *root;
} Slot;
#else
#error Unsupported slot size
#endif

_Static_assert(sizeof(Slot) == SLOT_BYTES && _Alignof(Slot) == 8, "slot layout");

typedef enum { SLOTS, ROOT, VIEW, ALLOCATION_KINDS } AllocationKind;
typedef struct {
    size_t live, usable, peak_live, peak_usable, allocations, frees;
} Usage;
static Usage usage[ALLOCATION_KINDS];
static size_t peak_live, peak_usable, reallocations, moves, moved_slot_bytes;
static size_t retains, releases, copied_body_bytes, initialized_body_bytes;
static size_t retained_source_bytes;
static bool trace;

static size_t measured(size_t *peak, size_t amount) {
    if (amount > *peak) *peak = amount;
    return amount;
}

static void account(AllocationKind kind, void *pointer, size_t requested) {
    if (!trace) return;
    Usage *stats = &usage[kind];
    stats->live += requested;
    stats->usable += malloc_usable_size(pointer);
    measured(&stats->peak_live, stats->live);
    measured(&stats->peak_usable, stats->usable);
    size_t live = 0, usable = 0;
    for (int i = 0; i < ALLOCATION_KINDS; ++i) {
        live += usage[i].live;
        usable += usage[i].usable;
    }
    measured(&peak_live, live);
    measured(&peak_usable, usable);
}

static void *allocate(AllocationKind kind, size_t bytes) {
    void *result = malloc(bytes);
    if (!result) abort();
    if (trace) ++usage[kind].allocations;
    account(kind, result, bytes);
    return result;
}

static void release(AllocationKind kind, void *pointer, size_t requested) {
    if (trace) {
        Usage *stats = &usage[kind];
        stats->live -= requested;
        stats->usable -= malloc_usable_size(pointer);
        ++stats->frees;
    }
    free(pointer);
}

static Range whole(Root *root) {
    return (Range){root, 0, root->bytes, root->points};
}

static Root *new_root(size_t bytes, size_t points) {
    if (bytes > PTRDIFF_MAX - sizeof(Root)) abort();
    Root *root = allocate(ROOT, sizeof(*root) + bytes);
    root->owners = 1;
    root->bytes = bytes;
    root->points = points;
    root->data = root->body;
#if SLOT_BYTES == 8
    root->whole = whole(root);
#endif
    return root;
}

static void retain(Root *root) {
    if (root->owners) {
        assert(root->owners < SIZE_MAX);
        ++root->owners;
        if (trace) ++retains;
    }
}

static void drop_root(Root *root) {
    if (root->owners) {
        if (trace) ++releases;
        if (!--root->owners) release(ROOT, root, sizeof(*root) + root->bytes);
    }
}

static bool fits(Range view) {
    if (view.start > view.root->bytes || view.bytes > view.root->bytes - view.start
        || view.points > view.bytes) return false;
#if SLOT_BYTES == 16
    return view.start <= UINT32_MAX && view.bytes <= UINT16_MAX && view.points <= UINT16_MAX;
#elif SLOT_BYTES == 24
    return view.bytes <= UINT32_MAX && view.points <= UINT32_MAX;
#else
    return true;
#endif
}

static Slot encode(Range view) {
    assert(fits(view));
#if SLOT_BYTES == 8
    Root *root = view.root;
    if (view.start == 0 && view.bytes == root->bytes && view.points == root->points)
        return &root->whole;
    Range *descriptor = allocate(VIEW, sizeof(*descriptor));
    *descriptor = view;
    return descriptor;
#elif SLOT_BYTES == 16
    return (Slot){view.root, (uint32_t)view.start, (uint16_t)view.bytes, (uint16_t)view.points};
#elif SLOT_BYTES == 24
    return (Slot){view.root->data + view.start, view.root, (uint32_t)view.bytes, (uint32_t)view.points};
#elif SLOT_BYTES == 32
    return (Slot){view.root->data + view.start, view.root, view.bytes, view.points};
#else
    return (Slot){view.root->data + view.start, view.points, 16, view.bytes, view.root};
#endif
}

static Range decode(Slot slot) {
#if SLOT_BYTES == 8
    return *slot;
#elif SLOT_BYTES == 16
    return (Range){slot.root, slot.start, slot.bytes, slot.points};
#else
    return (Range){slot.root, (size_t)(slot.data - slot.root->data), slot.bytes, slot.points};
#endif
}

static void drop(Slot slot) {
    Root *root = decode(slot).root;
#if SLOT_BYTES == 8
    if (slot != &root->whole) release(VIEW, (void *)slot, sizeof(*slot));
#endif
    drop_root(root);
}

static void push(PyrList *list, Range view) {
    if (list->len == list->cap) {
        const uintptr_t before = (uintptr_t)list->data;
        if (trace && before) {
            usage[SLOTS].live -= list->cap * sizeof(Slot);
            usage[SLOTS].usable -= malloc_usable_size(list->data);
        }
        if (pyr_native_list_reserve_one(list, sizeof(Slot))) abort();
        if (trace) {
            ++reallocations;
            if (!before) ++usage[SLOTS].allocations;
            else if (before != (uintptr_t)list->data) {
                ++moves;
                moved_slot_bytes += list->len * sizeof(Slot);
            }
        }
        account(SLOTS, list->data, list->cap * sizeof(Slot));
    }
    ((Slot *)list->data)[list->len++] = encode(view);
}

static uint64_t checksum(Range view) {
    if (!view.bytes) return 0;
    const unsigned char *s = view.root->data + view.start;
    return view.points + s[0] * 3 + s[view.bytes - 1];
}

static uint64_t now(void) {
    struct timespec time;
    if (clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &time)) abort();
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + time.tv_nsec;
}

static const unsigned char hello[] = "start";
static const unsigned char ending[] = "end\xc3\xa9" "!";
static Root static_first = {.bytes = sizeof(hello) - 1, .points = 5, .data = hello};
static Root static_second = {.bytes = sizeof(ending) - 1, .points = 5, .data = ending};

static void set_pattern(Root *root) {
    const unsigned char pattern[] = "a\xc3\xa9\xc3\xa9";
    assert(root->bytes % 5 == 0);
    for (size_t i = 0; i < root->bytes; i += 5) memcpy(root->body + i, pattern, 5);
    if (trace) initialized_body_bytes += root->bytes;
}

static Root *unique_short(size_t index) {
    static const unsigned char runes[] = "\xf0\x9f\x98\x80";
    Root *root = new_root(12, 9);
    memcpy(root->body + 8, runes, 4);
    for (size_t digit = 0; digit < 8; ++digit) {
        root->body[digit] = (unsigned char)('a' + (index & 15));
        index >>= 4;
    }
    if (trace) initialized_body_bytes += root->bytes;
    return root;
}

static void self_test(void) {
    Root *root = new_root(10, 6);
    set_pattern(root);
    Range first = {root, 0, 3, 2}, second = {root, 1, 4, 2};
    retain(root);
    Slot a = encode(first), b = encode(second);
    assert(checksum(decode(a)) == checksum(first));
    assert(checksum(decode(b)) == checksum(second));
    assert(!fits((Range){root, 8, 4, 1}));
    drop(a);
    assert(root->owners == 1);
    drop(b);
#if SLOT_BYTES == 16
    root = new_root(UINT16_MAX + 1u, 1);
    assert(!fits(whole(root)));
    drop_root(root);
#endif
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "self-test")) {
        self_test();
        return 0;
    }
    if (argc < 2 || argc > 3) return 2;
    trace = argc == 3 && !strcmp(argv[2], "--trace");
    size_t count;
    if (scanf("%zu", &count) != 1 || count > 10000000u) return 2;
    bool is_static = !strcmp(argv[1], "static");
    bool is_owned = !strcmp(argv[1], "owned");
    bool is_shared = !strcmp(argv[1], "shared");
    bool detaches = !strcmp(argv[1], "windows-detach");
    bool windows = detaches || !strcmp(argv[1], "windows");
    if (!(is_static || is_owned || is_shared || windows)) return 2;

    uint64_t start = now();
    Root *roots[2] = {NULL, NULL};
    if (is_static) {
        roots[0] = &static_first;
        roots[1] = &static_second;
#if SLOT_BYTES == 8
        for (size_t i = 0; i < 2; ++i) {
            roots[i]->whole = whole(roots[i]);
        }
#endif
    } else if (is_shared) {
        roots[0] = new_root(250, 150);
        roots[1] = new_root(255, 153);
        set_pattern(roots[0]);
        set_pattern(roots[1]);
    } else if (windows) {
        size_t bytes = (count + 3000000u) * 5;
        roots[0] = new_root(bytes, bytes / 5 * 3);
        set_pattern(roots[0]);
    }
    uint64_t prepared = now();
    PyrList list = {0};
    for (size_t i = 0; i < count; ++i) {
        Range view;
        if (is_owned) {
            view = whole(unique_short(i));
        } else if (windows) {
            const size_t parity = i & 1;
            view = (Range){roots[0], i * 5 + parity, 3 + parity, 2};
            if (detaches) {
                Root *copy = new_root(view.bytes, view.points);
                memcpy(copy->body, view.root->data + view.start, view.bytes);
                if (trace) copied_body_bytes += view.bytes;
                view = whole(copy);
            } else {
                retain(view.root);
            }
        } else {
            view = whole(roots[i & 1]);
            retain(view.root);
        }
        push(&list, view);
    }
    if (windows && !detaches && count) retained_source_bytes = roots[0]->bytes;
    for (size_t i = 0; i < 2; ++i) {
        if (roots[i]) drop_root(roots[i]);
    }
    uint64_t built = now();
    Slot *slots = list.data;
    uint64_t sum = 0;
    for (size_t i = 0; i < count; ++i) sum += checksum(decode(slots[i]));
    uint64_t scanned = now();
    uint32_t random = 367;
    for (size_t i = 0; i < count; ++i) {
        random = random * UINT32_C(1664525) + UINT32_C(1013904223);
        sum += checksum(decode(slots[random % count]));
    }
    uint64_t accessed = now();
    if (count) {
        size_t mid = count / 2;
        Slot popped = slots[mid];
        size_t shifted = (count - mid - 1) * sizeof(Slot);
        memmove(slots + mid, slots + mid + 1, shifted);
        if (trace) moved_slot_bytes += shifted;
        --list.len;
        sum += checksum(decode(popped));
        drop(popped);
    }
    for (size_t i = 0; i < list.len; ++i) drop(slots[i]);
    if (slots) release(SLOTS, slots, list.cap * sizeof(Slot));
    uint64_t cleaned = now();
    printf("{\"checksum\":%" PRIu64 ",\"prepare_ns\":%" PRIu64
           ",\"build_ns\":%" PRIu64 ",\"scan_ns\":%" PRIu64 ",\"random_ns\":%" PRIu64
           ",\"pop_and_drop_ns\":%" PRIu64 ",\"capacity\":%zu,\"root_header_bytes\":%zu,"
           "\"retained_source_bytes\":%zu", sum, prepared - start, built - prepared,
           scanned - built, accessed - scanned, cleaned - accessed, list.cap,
           sizeof(Root), retained_source_bytes);
    if (trace) {
        const char *keys[] = {"slots", "roots", "indirect_views"};
        printf(",\"trace\":{\"peak_requested\":%zu,\"peak_allocator_usable\":%zu,"
               "\"reallocations\":%zu,\"relocations\":%zu,\"slot_bytes_moved\":%zu,"
               "\"body_bytes_copied\":%zu,\"body_bytes_initialized\":%zu,"
               "\"retains\":%zu,\"releases\":%zu", peak_live, peak_usable,
               reallocations, moves, moved_slot_bytes, copied_body_bytes,
               initialized_body_bytes, retains, releases);
        for (int i = 0; i < ALLOCATION_KINDS; ++i) {
            const Usage *stats = &usage[i];
            assert(stats->live == 0 && stats->usable == 0 && stats->allocations == stats->frees);
            printf(",\"%s\":{\"allocations\":%zu,\"frees\":%zu,"
                   "\"peak_requested\":%zu,\"peak_allocator_usable\":%zu}",
                   keys[i], stats->allocations, stats->frees, stats->peak_live, stats->peak_usable);
        }
        printf("}");
    }
    puts("}");
    return 0;
}
