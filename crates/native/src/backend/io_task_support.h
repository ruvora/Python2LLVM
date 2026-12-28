#ifndef PYR_NATIVE_IO_TASK_SUPPORT_H
#define PYR_NATIVE_IO_TASK_SUPPORT_H

#include "io_reactor.h"

enum PyrReadTaskState {
    PYR_TASK_NEW, PYR_TASK_WAITING, PYR_TASK_COMPLETE, PYR_TASK_TAKEN,
    PYR_TASK_FAILED, PYR_TASK_CANCELLED
};

typedef struct {
    PyrTcp tcp;
    PyrReactor *reactor;
    unsigned char *buffer;
    size_t used, limit;
    uint64_t generation;
    int failure;
    enum PyrReadTaskState state;
} PyrReadTask;

#define PYR_READ_TASK_INIT {.tcp = PYR_TCP_INIT}

/* Waiting tasks have stable addresses and retain their registration and
 * buffer until one terminal transition. The reactor outlives its waiting tasks. */
int pyr_read_task_start(PyrReadTask *task, PyrReactor *reactor, int64_t port, int64_t limit);
int pyr_read_task_resume(PyrReadTask *task, uint64_t generation);
int pyr_read_task_cancel(PyrReadTask *task);
int pyr_read_task_take(PyrReadTask *task, PyrBytes *out);

int pyr_native_tcp_receive(PyrBytes *out, int64_t port, int64_t capacity, int64_t timeout_ms);

typedef struct {
    PyrTcp tcp;
    PyrReactor *reactor;
    PyrBytes bytes;
    uint64_t sent, generation;
    enum PyrReadTaskState state;
} PyrWriteTask;

#define PYR_WRITE_TASK_INIT {.tcp = PYR_TCP_INIT}

/* On success, move the connected descriptor and the owned buffer into the
 * task. On failure both inputs remain owned by the caller. */
int pyr_write_task_start(PyrWriteTask *task, PyrReactor *reactor, PyrTcp *tcp, PyrBytes *bytes);
int pyr_write_task_resume(PyrWriteTask *task, uint64_t generation);
int pyr_write_task_cancel(PyrWriteTask *task);
/* Complete tasks return the still-open descriptor into an empty destination. */
int pyr_write_task_take(PyrWriteTask *task, PyrTcp *out);

#endif
