/* Observe the release of the three drained journal allocations in the frozen ELF. */
#include <fcntl.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <unistd.h>

extern void __libc_free(void *);

static const char *witness_file;
static _Atomic uintptr_t targets[3];
static _Atomic int armed;

#define REPORT(text) ((void)write(STDERR_FILENO, text, sizeof(text) - 1))

static void arm_witness(int signal_number) {
    (void)signal_number;
    int input = open(witness_file, O_RDONLY);
    if (input < 0) return;
    uintptr_t addresses[3];
    ssize_t count = read(input, addresses, sizeof(addresses));
    (void)close(input);
    if (count == (ssize_t)sizeof(addresses)) {
        for (int index = 0; index < 3; index++) {
            atomic_store_explicit(&targets[index], addresses[index], memory_order_relaxed);
        }
        atomic_store_explicit(&armed, 1, memory_order_release);
        REPORT("V179_RELEASE_ARMED\n");
    }
}

__attribute__((constructor)) static void configure_witness(void) {
    witness_file = getenv("PYR_V179_RELEASE_WITNESS");
    if (!witness_file) return;
    struct sigaction action = {0};
    action.sa_handler = arm_witness;
    action.sa_flags = SA_RESTART;
    sigemptyset(&action.sa_mask);
    (void)sigaction(SIGUSR1, &action, NULL);
}

void free(void *pointer) {
    if (atomic_load_explicit(&armed, memory_order_acquire) && pointer) {
        uintptr_t address = (uintptr_t)pointer;
        if (address == atomic_load_explicit(&targets[0], memory_order_relaxed)) REPORT("V179_RELEASE_SLOTS\n");
        if (address == atomic_load_explicit(&targets[1], memory_order_relaxed)) REPORT("V179_RELEASE_DESCRIPTOR\n");
        if (address == atomic_load_explicit(&targets[2], memory_order_relaxed)) REPORT("V179_RELEASE_STATE\n");
    }
    __libc_free(pointer);
}
