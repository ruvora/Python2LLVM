/* Only linked into diagnostic ELFs. Counters are snapshots at print boundaries. */
#define PYR_TRACE_USABLE_BYTES
#include "list_allocator_trace.c"

static uint64_t record_retains, record_releases, slot_bytes, markers;

void record_trace_retain(void) { ++record_retains; }
void record_trace_release(void) { ++record_releases; }
void record_trace_slots(uint64_t bytes) { slot_bytes += bytes; }

void record_trace_marker(void) {
    fprintf(stderr, "{\"marker\":%" PRIu64 ",\"record_retains\":%" PRIu64
        ",\"record_releases\":%" PRIu64 ",\"explicit_slot_bytes\":%" PRIu64
        ",\"malloc\":%zu,\"realloc\":%zu,\"free\":%zu,\"live\":%zu,\"live_requested_bytes\":%zu}\n",
        ++markers, record_retains, record_releases, slot_bytes, mallocs, reallocs, frees, live, live_bytes);
}

__attribute__((destructor)) static void record_trace_final(void) { record_trace_marker(); }
