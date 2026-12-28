#include <stdio.h>
#include <stdint.h>

/* These counters are linked only into the separate stage 6 trace ELFs. */
static unsigned retains, releases, cleanup, c_retains, c_releases;
static unsigned depth, deepest;

void pyr_v171_owner_event(unsigned event) {
    switch (event) {
    case 0: ++retains; break;
    case 1: ++releases; break;
    case 2:
        ++cleanup;
        ++depth;
        if (depth > deepest) deepest = depth;
        break;
    case 3: --depth; break;
    }
}

void pyr_record_dict_event(unsigned event) {
    if (event == 2) ++c_retains;
    if (event == 3) ++c_releases;
}

__attribute__((destructor))
static void stats(void) {
    fprintf(stderr, "owners {\"llvm_retains\":%u,\"llvm_releases\":%u,\"last_owner_cleanups\":%u,"
            "\"deepest_cleanup\":%u,\"cleanup_depth_at_exit\":%u,\"c_retains\":%u,\"c_releases\":%u}\n",
            retains, releases, cleanup, deepest, depth, c_retains, c_releases);
}
