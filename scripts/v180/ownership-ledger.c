/* Test-only glibc hooks for measuring new live allocations in the exact service ELF. */
#include <errno.h>
#include <signal.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <unistd.h>

extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);

#define SLOT_COUNT 65536u
#define DELETED ((uintptr_t)1)

struct Allocation {
    uintptr_t address;
    size_t size;
};

struct Allocation pyr_v180_allocations[SLOT_COUNT];
unsigned int pyr_v180_ledger_overflow;
static volatile sig_atomic_t armed;
static atomic_flag lock = ATOMIC_FLAG_INIT;

static void arm(int signal) {
    (void)signal;
    armed = 1;
    (void)write(STDERR_FILENO, "V180_LEDGER_ARMED\n", sizeof("V180_LEDGER_ARMED\n") - 1);
}

__attribute__((constructor)) static void configure(void) {
    struct sigaction action = {0};
    action.sa_handler = arm;
    action.sa_flags = SA_RESTART;
    sigemptyset(&action.sa_mask);
    (void)sigaction(SIGUSR1, &action, NULL);
}

static void update(void *pointer, size_t size, int remove) {
    if (!armed || !pointer)
        return;
    uintptr_t address = (uintptr_t)pointer;
    size_t first = ((address >> 4) ^ (address >> 16)) % SLOT_COUNT;
    size_t deleted = SLOT_COUNT;
    while (atomic_flag_test_and_set_explicit(&lock, memory_order_acquire)) {}
    for (size_t step = 0; step < SLOT_COUNT; step++) {
        size_t index = (first + step) % SLOT_COUNT;
        uintptr_t current = pyr_v180_allocations[index].address;
        if (current == address || current == 0) {
            if (remove) {
                if (current == address)
                    pyr_v180_allocations[index] = (struct Allocation){DELETED, 0};
            } else {
                if (!current && deleted != SLOT_COUNT)
                    index = deleted;
                pyr_v180_allocations[index] = (struct Allocation){address, size};
            }
            goto done;
        }
        if (current == DELETED && deleted == SLOT_COUNT)
            deleted = index;
    }
    if (!remove) {
        if (deleted != SLOT_COUNT)
            pyr_v180_allocations[deleted] = (struct Allocation){address, size};
        else
            pyr_v180_ledger_overflow = 1;
    }
done:
    atomic_flag_clear_explicit(&lock, memory_order_release);
}

void *malloc(size_t size) {
    void *pointer = __libc_malloc(size);
    update(pointer, size, 0);
    return pointer;
}

void *calloc(size_t count, size_t size) {
    void *pointer = __libc_calloc(count, size);
    update(pointer, count * size, 0);
    return pointer;
}

void *realloc(void *pointer, size_t size) {
    uintptr_t previous = (uintptr_t)pointer;
    void *next = __libc_realloc(pointer, size);
    if (next || size == 0) {
        update((void *)previous, 0, 1);
        update(next, size, 0);
    }
    return next;
}

int posix_memalign(void **output, size_t alignment, size_t size) {
    if (alignment < sizeof(void *) || (alignment & (alignment - 1)))
        return EINVAL;
    void *pointer = __libc_memalign(alignment, size);
    if (!pointer)
        return ENOMEM;
    update(pointer, size, 0);
    *output = pointer;
    return 0;
}

void free(void *pointer) {
    update(pointer, 0, 1);
    __libc_free(pointer);
}
