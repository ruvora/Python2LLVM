#include "io_task_support.h"
#include "io_external_receive.h"
#include <errno.h>
#include <netinet/in.h>
#include <stdlib.h>
#include <sys/socket.h>

enum { IO_ERROR = 7 };
static const unsigned char empty[1];

static int finish(PyrReadTask *task, enum PyrReadTaskState state, int failure) {
    int closed = task->generation != 0 ? pyr_reactor_close_tcp(task->reactor, task->generation)
                                       : pyr_io_tcp_close(&task->tcp);
    task->generation = 0;
    task->reactor = NULL;
    task->failure = failure != 0 ? failure : closed;
    task->state = task->failure != 0 && state != PYR_TASK_CANCELLED ? PYR_TASK_FAILED : state;
    if (task->state != PYR_TASK_COMPLETE) {
        free(task->buffer);
        task->buffer = NULL;
        task->used = 0;
    }
    return task->failure;
}

int pyr_read_task_start(PyrReadTask *task, PyrReactor *reactor, int64_t port, int64_t limit) {
    if (task->state != PYR_TASK_NEW || limit < 0 || limit > 64 * 1024 * 1024
        || port <= 0 || port > UINT16_MAX) {
        return VALUE_ERROR;
    }
    if (limit == 0) {
        task->state = PYR_TASK_COMPLETE;
        return 0;
    }
    task->limit = (size_t)limit;
    task->reactor = reactor;
    task->buffer = malloc(task->limit);
    if (task->buffer == NULL) {
        return finish(task, PYR_TASK_FAILED, MEMORY_ERROR);
    }
    int status = pyr_io_tcp_connect(&task->tcp, port);
    if (status == 0) {
        status = pyr_reactor_add(reactor, &task->tcp, PYR_READY_READ, &task->generation);
    }
    if (status != 0) {
        return finish(task, PYR_TASK_FAILED, status);
    }
    task->state = PYR_TASK_WAITING;
    return 0;
}

int pyr_read_task_resume(PyrReadTask *task, uint64_t generation) {
    if (task->state != PYR_TASK_WAITING || generation != task->generation) {
        return VALUE_ERROR;
    }
    PyrTransfer result;
    int status = pyr_reactor_read(task->reactor, generation, task->buffer + task->used,
                                  task->limit - task->used, &result);
    if (status != 0) {
        return finish(task, PYR_TASK_FAILED, status);
    }
    task->used += result.count;
    if (result.state == PYR_TRANSFER_EOF || task->used == task->limit) {
        return finish(task, PYR_TASK_COMPLETE, 0);
    }
    return 0;
}

int pyr_read_task_cancel(PyrReadTask *task) {
    if (task->state == PYR_TASK_WAITING || task->state == PYR_TASK_COMPLETE || task->state == PYR_TASK_NEW) {
        return finish(task, PYR_TASK_CANCELLED, 0);
    }
    return 0;
}

int pyr_read_task_take(PyrReadTask *task, PyrBytes *out) {
    *out = (PyrBytes){empty, 0, NULL};
    if (task->state != PYR_TASK_COMPLETE) {
        return VALUE_ERROR;
    }
    if (task->used != 0) {
        *out = (PyrBytes){task->buffer, task->used, task->buffer};
    } else {
        free(task->buffer);
    }
    task->buffer = NULL;
    task->state = PYR_TASK_TAKEN;
    return 0;
}

struct PyrExternalReceive {
    PyrReadTask task;
    int64_t deadline;
    int connecting;
    int pending_concat;
    PyrBytes prefix;
    PyrReceiveConcat concat;
};

static int start_external_connect(PyrExternalReceive *frame, PyrReactor *reactor, int64_t port, size_t limit) {
    PyrReadTask *task = &frame->task;
    task->buffer = malloc(limit);
    if (task->buffer == NULL) {
        return MEMORY_ERROR;
    }
    task->limit = limit;
    task->reactor = reactor;
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) {
        return finish(task, PYR_TASK_FAILED, IO_ERROR);
    }
    task->tcp = (PyrTcp){{fd, 1, 0}, 0};
    const struct sockaddr_in local = {.sin_family = AF_INET, .sin_port = htons((uint16_t)port),
                                      .sin_addr = {.s_addr = htonl(INADDR_LOOPBACK)}};
    if (connect(fd, (const struct sockaddr *)&local, sizeof(local)) < 0) {
        if (errno != EINPROGRESS) {
            return finish(task, PYR_TASK_FAILED, IO_ERROR);
        }
        frame->connecting = 1;
    }
    unsigned interests = frame->connecting ? PYR_READY_WRITE : PYR_READY_READ;
    int status = pyr_reactor_add(reactor, &task->tcp, interests, &task->generation);
    if (status != 0) {
        return finish(task, PYR_TASK_FAILED, status);
    }
    task->state = PYR_TASK_WAITING;
    return 0;
}

int pyr_external_receive_start(PyrExternalReceive **out, PyrReactor *reactor,
                                int64_t port, int64_t limit, int64_t timeout_ms) {
    if (*out != NULL || reactor->fd < 0 || port <= 0 || port > UINT16_MAX
        || limit < 0 || limit > 64 * 1024 * 1024 || timeout_ms < 0 || timeout_ms > 60000) {
        return VALUE_ERROR;
    }
    int64_t now;
    int status = pyr_reactor_now(&now);
    if (status != 0) {
        return status;
    }
    PyrExternalReceive *frame = malloc(sizeof(*frame));
    if (frame == NULL) {
        return MEMORY_ERROR;
    }
    int64_t delay = timeout_ms * INT64_C(1000000);
    *frame = (PyrExternalReceive){.task = PYR_READ_TASK_INIT,
        .deadline = now <= INT64_MAX - delay ? now + delay : INT64_MAX};
    if (limit == 0) {
        frame->task.state = PYR_TASK_COMPLETE;
    } else {
        status = start_external_connect(frame, reactor, port, (size_t)limit);
    }
    if (status != 0) {
        free(frame);
        return status;
    }
    *out = frame;
    return 0;
}

static int settle_external(PyrExternalReceive *frame, int status) {
    PyrReadTask *task = &frame->task;
    if (!frame->pending_concat || task->state == PYR_TASK_WAITING) {
        return status;
    }
    if (task->state == PYR_TASK_COMPLETE) {
        PyrBytes payload;
        status = pyr_read_task_take(task, &payload);
        if (status == 0) {
            PyrBytes result;
            status = frame->concat(&result, frame->prefix.data, frame->prefix.length,
                                   payload.data, payload.length);
            free(payload.allocation);
            if (status == 0) {
                task->buffer = result.allocation;
                task->used = result.length;
                task->state = PYR_TASK_COMPLETE;
            }
        }
        if (status != 0) {
            task->failure = status;
            task->state = PYR_TASK_FAILED;
        }
    }
    free(frame->prefix.allocation);
    frame->prefix = (PyrBytes){0};
    frame->pending_concat = 0;
    return status;
}

int pyr_external_receive_start_concat(PyrExternalReceive **out, PyrReactor *reactor,
    int64_t port, int64_t limit, int64_t timeout, const unsigned char *first, uint64_t first_length,
    const unsigned char *second, uint64_t second_length, PyrReceiveConcat concat) {
    if (*out != NULL) {
        return VALUE_ERROR;
    }
    PyrBytes prefix;
    int status = concat(&prefix, first, first_length, second, second_length);
    if (status != 0) {
        return status;
    }
    PyrExternalReceive *frame = NULL;
    status = pyr_external_receive_start(&frame, reactor, port, limit, timeout);
    if (status != 0) {
        free(prefix.allocation);
        return status;
    }
    frame->prefix = prefix;
    frame->pending_concat = 1;
    frame->concat = concat;
    status = settle_external(frame, 0);
    if (status != 0) {
        free(frame);
        return status;
    }
    *out = frame;
    return 0;
}

int pyr_external_receive_event(PyrExternalReceive *frame, uint64_t generation) {
    PyrReadTask *task = &frame->task;
    if (task->state != PYR_TASK_WAITING || task->generation != generation) {
        return VALUE_ERROR;
    }
    if (frame->connecting) {
        int failure;
        socklen_t length = sizeof(failure);
        if (getsockopt(task->tcp.owner.fd, SOL_SOCKET, SO_ERROR, &failure, &length) < 0 || failure != 0) {
            return settle_external(frame, finish(task, PYR_TASK_FAILED, IO_ERROR));
        }
        int status = pyr_reactor_modify(task->reactor, generation, PYR_READY_READ);
        if (status != 0) {
            return settle_external(frame, finish(task, PYR_TASK_FAILED, status));
        }
        frame->connecting = 0;
    }
    return settle_external(frame, pyr_read_task_resume(task, generation));
}

int pyr_external_receive_expire(PyrExternalReceive *frame) {
    if (frame->task.state != PYR_TASK_WAITING) {
        return frame->task.failure;
    }
    int64_t now;
    int status = pyr_reactor_now(&now);
    if (status != 0 || now >= frame->deadline) {
        return settle_external(frame, finish(&frame->task, PYR_TASK_FAILED, status != 0 ? status : IO_ERROR));
    }
    return 0;
}

int pyr_external_receive_info(PyrExternalReceive *frame, uint64_t *generation, int64_t *deadline) {
    *generation = frame->task.generation;
    *deadline = frame->task.state == PYR_TASK_WAITING ? frame->deadline : -1;
    return frame->task.state;
}

int pyr_external_receive_cancel(PyrExternalReceive *frame) {
    return settle_external(frame, pyr_read_task_cancel(&frame->task));
}

int pyr_external_receive_take(PyrExternalReceive *frame, PyrBytes *out) {
    if (out->allocation != NULL || frame->task.state != PYR_TASK_COMPLETE) {
        return VALUE_ERROR;
    }
    return pyr_read_task_take(&frame->task, out);
}

int pyr_external_receive_drop(PyrExternalReceive *frame) {
    int status = pyr_external_receive_cancel(frame);
    free(frame);
    return status;
}

int pyr_native_tcp_receive(PyrBytes *out, int64_t port, int64_t capacity, int64_t timeout_ms) {
    *out = (PyrBytes){empty, 0, NULL};
    if (timeout_ms < 0 || timeout_ms > 60000) {
        return VALUE_ERROR;
    }
    PyrReactor reactor = PYR_REACTOR_INIT;
    PyrReadTask task = PYR_READ_TASK_INIT;
    int status = pyr_reactor_open(&reactor);
    if (status == 0) {
        status = pyr_read_task_start(&task, &reactor, port, capacity);
    }
    if (task.state == PYR_TASK_WAITING) {
        int64_t now;
        status = pyr_reactor_now(&now);
        if (status == 0) {
            int64_t delay = timeout_ms * INT64_C(1000000);
            int64_t deadline = now <= INT64_MAX - delay ? now + delay : INT64_MAX;
            while (status == 0 && task.state == PYR_TASK_WAITING) {
                PyrReady event;
                size_t count;
                status = pyr_reactor_wait(&reactor, &event, 1, deadline, &count);
                if (status == 0) {
                    status = count == 0 ? IO_ERROR : pyr_read_task_resume(&task, event.generation);
                }
                if (status == 0 && task.state == PYR_TASK_WAITING) {
                    status = pyr_reactor_now(&now);
                    if (status == 0 && now >= deadline) {
                        status = IO_ERROR;
                    }
                }
            }
        }
    }
    if (status != 0) {
        pyr_read_task_cancel(&task);
    }
    int closed = pyr_reactor_close(&reactor);
    if (status == 0 && closed == 0) {
        return pyr_read_task_take(&task, out);
    }
    pyr_read_task_cancel(&task);
    return status != 0 ? status : closed;
}

static int finish_write(PyrWriteTask *task, enum PyrReadTaskState state, int failure) {
    int closed = 0;
    if (task->generation != 0) {
        if (state == PYR_TASK_COMPLETE) {
            closed = pyr_reactor_remove(task->reactor, task->generation);
            if (closed != 0) {
                pyr_reactor_close_tcp(task->reactor, task->generation);
            }
        } else {
            closed = pyr_reactor_close_tcp(task->reactor, task->generation);
        }
    } else if (state != PYR_TASK_COMPLETE) {
        closed = pyr_io_tcp_close(&task->tcp);
    }
    free(task->bytes.allocation);
    task->bytes = (PyrBytes){0};
    task->generation = 0;
    task->reactor = NULL;
    task->state = closed != 0 && state == PYR_TASK_COMPLETE ? PYR_TASK_FAILED : state;
    return failure != 0 ? failure : closed;
}

int pyr_write_task_start(PyrWriteTask *task, PyrReactor *reactor, PyrTcp *tcp, PyrBytes *bytes) {
    if (task->state != PYR_TASK_NEW || !tcp->owner.owns || tcp->owner.registered
        || tcp->owner.fd < 0 || tcp->write_closed || bytes->length > 64 * 1024 * 1024
        || (bytes->length != 0 && (bytes->data == NULL || bytes->allocation == NULL))) {
        return VALUE_ERROR;
    }
    task->tcp = *tcp;
    if (bytes->length != 0) {
        int status = pyr_reactor_add(reactor, &task->tcp, PYR_READY_WRITE, &task->generation);
        if (status != 0) {
            task->tcp = (PyrTcp)PYR_TCP_INIT;
            return status;
        }
    }
    *tcp = (PyrTcp)PYR_TCP_INIT;
    task->bytes = *bytes;
    *bytes = (PyrBytes){0};
    task->reactor = reactor;
    task->state = PYR_TASK_WAITING;
    return task->bytes.length == 0 ? finish_write(task, PYR_TASK_COMPLETE, 0) : 0;
}

int pyr_write_task_resume(PyrWriteTask *task, uint64_t generation) {
    if (task->state != PYR_TASK_WAITING || generation != task->generation) {
        return VALUE_ERROR;
    }
    // Limit a ready task to one bounded send before returning to the loop.
    uint64_t end = task->sent + 64 * 1024;
    PyrBytes view = task->bytes;
    if (view.length > end) {
        view.length = end;
    }
    PyrTransfer progress;
    int status = pyr_reactor_write(task->reactor, generation, &view, task->sent, &progress);
    if (status != 0) {
        return finish_write(task, PYR_TASK_FAILED, status);
    }
    task->sent += progress.count;
    return task->sent == task->bytes.length ? finish_write(task, PYR_TASK_COMPLETE, 0) : 0;
}

int pyr_write_task_cancel(PyrWriteTask *task) {
    if (task->state == PYR_TASK_NEW || task->state == PYR_TASK_WAITING || task->state == PYR_TASK_COMPLETE) {
        return finish_write(task, PYR_TASK_CANCELLED, 0);
    }
    return 0;
}

int pyr_write_task_take(PyrWriteTask *task, PyrTcp *out) {
    if (task->state != PYR_TASK_COMPLETE || out->owner.owns || out->owner.registered || out->owner.fd >= 0) {
        return VALUE_ERROR;
    }
    *out = task->tcp;
    task->tcp = (PyrTcp)PYR_TCP_INIT;
    task->state = PYR_TASK_TAKEN;
    return 0;
}
