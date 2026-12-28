/* Relink a native workload with counters. Run this outside CPU measurements. */
#define PYR_STRDICT_REFERENCE_VALUES
#define PYR_STRREFDICT_TRACE_CPU
#include "../../src/backend/strdict_support.c"
#include <inttypes.h>

static uint64_t generated_encodes, generated_decodes;
void pyr_test_strdict_encode(void) { ++generated_encodes; }
void pyr_test_strdict_decode(void) { ++generated_decodes; }

static __attribute__((destructor)) void report(void) {
    fprintf(stderr,
        "{\"probes\":%" PRIu64 ",\"tombstones\":%" PRIu64 ",\"vacant_probes\":%" PRIu64
        ",\"compactions\":%" PRIu64 ",\"scanned_rows\":%" PRIu64
        ",\"live_on_compaction\":%" PRIu64 ",\"dead_on_compaction\":%" PRIu64
        ",\"moved_rows\":%" PRIu64 ",\"moved_bytes\":%" PRIu64
        ",\"rebuild_hashes\":%" PRIu64 ",\"rebuild_cache_hits\":%" PRIu64
        ",\"runtime_encodes\":%" PRIu64 ",\"runtime_decodes\":%" PRIu64
        ",\"generated_encodes\":%" PRIu64 ",\"generated_decodes\":%" PRIu64
        ",\"descriptor_allocations\":%" PRIu64 ",\"scratch_allocations\":%" PRIu64
        ",\"tail_deletions\":%" PRIu64 ",\"reinsert_tail_hits\":%" PRIu64 "}\n",
        cpu_trace.probes, cpu_trace.tombstones, cpu_trace.vacant_probes,
        cpu_trace.compactions, cpu_trace.scanned_rows,
        cpu_trace.live_on_compaction, cpu_trace.dead_on_compaction,
        cpu_trace.moved_rows, cpu_trace.moved_bytes,
        cpu_trace.rebuild_hashes, cpu_trace.rebuild_cache_hits, cpu_trace.encodes, cpu_trace.decodes,
        generated_encodes, generated_decodes, cpu_trace.descriptor_allocations, cpu_trace.scratch_allocations,
        cpu_trace.tail_deletions, cpu_trace.reinsert_tail_hits);
}
