#ifndef PYR_NATIVE_IO_REACTOR_H
#define PYR_NATIVE_IO_REACTOR_H

#include "io_support.h"
#include "list_support.h"
#include <stddef.h>

enum { PYR_REACTOR_CAPACITY = 64 };
enum PyrReadyFlags { PYR_READY_READ = 1, PYR_READY_WRITE = 2, PYR_READY_HANGUP = 4, PYR_READY_ERROR = 8 };
enum PyrTransferState { PYR_TRANSFER_EMPTY, PYR_TRANSFER_DATA, PYR_TRANSFER_EOF, PYR_TRANSFER_RETRY };

typedef struct {
    enum PyrTransferState state;
    size_t count;
} PyrTransfer;

typedef struct {
    uint64_t generation;
    unsigned flags;
} PyrReady;

typedef struct {
    PyrTcp *tcp;
    uint64_t generation;
} PyrRegistration;

typedef struct {
    int fd;
    uint64_t next_generation;
    PyrRegistration slots[PYR_REACTOR_CAPACITY];
} PyrReactor;

#define PYR_REACTOR_INIT {.fd = -1, .next_generation = 1}

/* Single-threaded reactor. The registered PyrTcp stays at its original address
 * through removal. Events carry a generation and never carry a buffer pointer. */
int pyr_reactor_open(PyrReactor *reactor);
int pyr_reactor_add(PyrReactor *reactor, PyrTcp *tcp, unsigned interests, uint64_t *generation);
int pyr_reactor_modify(PyrReactor *reactor, uint64_t generation, unsigned interests);
int pyr_reactor_remove(PyrReactor *reactor, uint64_t generation);
int pyr_reactor_close_tcp(PyrReactor *reactor, uint64_t generation);
int pyr_reactor_close(PyrReactor *reactor);

/* Deadline is absolute CLOCK_MONOTONIC nanoseconds, or -1 for no deadline.
 * A successful zero count means the deadline expired. */
int pyr_reactor_now(int64_t *now);
int pyr_reactor_wait(const PyrReactor *reactor, PyrReady *events, size_t capacity,
                     int64_t deadline, size_t *count);

/* Work memory stays with the caller. A nonempty DATA result gives the exact
 * prefix read or written, and RETRY leaves the supplied byte range untouched. */
int pyr_reactor_read(const PyrReactor *reactor, uint64_t generation, unsigned char *work,
                     size_t capacity, PyrTransfer *out);
int pyr_reactor_write(const PyrReactor *reactor, uint64_t generation, const PyrBytes *bytes,
                      uint64_t start, PyrTransfer *out);

/* Scoped compiler entry point for an already-sized bytearray. */
int pyr_native_tcp_read_into(int64_t out[2], int64_t port, PyrList *buffer, int64_t timeout_ms);

#endif
