#define _POSIX_C_SOURCE 200809L
#include "io_reactor.h"
#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

enum { IO_ERROR = 7 };
static const int64_t NS_PER_SECOND = 1000000000;
static const int64_t NS_PER_MILLISECOND = 1000000;

static int slot_for(const PyrReactor *reactor, uint64_t generation) {
    if (reactor->fd >= 0 && generation != 0) {
        for (int i = 0; i < PYR_REACTOR_CAPACITY; ++i) {
            if (reactor->slots[i].generation == generation) {
                return i;
            }
        }
    }
    return -1;
}

static uint32_t event_mask(unsigned interests) {
    if (interests == 0 || (interests & ~(PYR_READY_READ | PYR_READY_WRITE)) != 0) {
        return 0;
    }
    uint32_t mask = 0;
    if (interests & PYR_READY_READ) {
        mask |= EPOLLIN | EPOLLRDHUP;
    }
    if (interests & PYR_READY_WRITE) {
        mask |= EPOLLOUT;
    }
    return mask;
}

int pyr_reactor_open(PyrReactor *reactor) {
    if (reactor->fd >= 0) {
        return VALUE_ERROR;
    }
    int fd = epoll_create1(EPOLL_CLOEXEC);
    if (fd < 0) {
        return IO_ERROR;
    }
    reactor->fd = fd;
    return 0;
}

int pyr_reactor_add(PyrReactor *reactor, PyrTcp *tcp, unsigned interests, uint64_t *generation) {
    *generation = 0;
    uint32_t mask = event_mask(interests);
    if (reactor->fd < 0 || !tcp->owner.owns || tcp->owner.fd < 0 || tcp->owner.registered || mask == 0) {
        return VALUE_ERROR;
    }
    int i;
    for (i = 0; i < PYR_REACTOR_CAPACITY && reactor->slots[i].tcp != NULL; ++i) {}
    if (i == PYR_REACTOR_CAPACITY || reactor->next_generation == 0) {
        return IO_ERROR;
    }
    uint64_t next = reactor->next_generation;
    struct epoll_event event = {.events = mask, .data.u64 = next};
    if (epoll_ctl(reactor->fd, EPOLL_CTL_ADD, tcp->owner.fd, &event) < 0) {
        return IO_ERROR;
    }
    reactor->slots[i] = (PyrRegistration){tcp, next};
    reactor->next_generation = next + 1;
    tcp->owner.registered = 1;
    *generation = next;
    return 0;
}

int pyr_reactor_modify(PyrReactor *reactor, uint64_t generation, unsigned interests) {
    int i = slot_for(reactor, generation);
    uint32_t mask = event_mask(interests);
    if (i < 0 || mask == 0) {
        return VALUE_ERROR;
    }
    struct epoll_event event = {.events = mask, .data.u64 = generation};
    return epoll_ctl(reactor->fd, EPOLL_CTL_MOD, reactor->slots[i].tcp->owner.fd, &event) < 0 ? IO_ERROR : 0;
}

int pyr_reactor_remove(PyrReactor *reactor, uint64_t generation) {
    int i = slot_for(reactor, generation);
    if (i < 0) {
        return VALUE_ERROR;
    }
    PyrTcp *tcp = reactor->slots[i].tcp;
    if (epoll_ctl(reactor->fd, EPOLL_CTL_DEL, tcp->owner.fd, NULL) < 0) {
        return IO_ERROR;
    }
    reactor->slots[i] = (PyrRegistration){0};
    tcp->owner.registered = 0;
    return 0;
}

int pyr_reactor_close_tcp(PyrReactor *reactor, uint64_t generation) {
    int i = slot_for(reactor, generation);
    if (i < 0) {
        return VALUE_ERROR;
    }
    PyrTcp *tcp = reactor->slots[i].tcp;
    int status = pyr_reactor_remove(reactor, generation);
    if (status != 0) {
        // This descriptor has a single owner and no duplicate descriptors.
        // Closing it invalidates the kernel registration even if DEL failed.
        reactor->slots[i] = (PyrRegistration){0};
        tcp->owner.registered = 0;
    }
    int closed = pyr_io_tcp_close(tcp);
    return status != 0 ? status : closed;
}

int pyr_reactor_close(PyrReactor *reactor) {
    if (reactor->fd < 0) {
        return 0;
    }
    for (int i = 0; i < PYR_REACTOR_CAPACITY; ++i) {
        if (reactor->slots[i].tcp != NULL) {
            return IO_ERROR;
        }
    }
    int fd = reactor->fd;
    reactor->fd = -1;
    return close(fd) < 0 ? IO_ERROR : 0;
}

int pyr_reactor_now(int64_t *now) {
    struct timespec time;
    if (clock_gettime(CLOCK_MONOTONIC, &time) < 0 || time.tv_sec < 0
        || time.tv_sec > (INT64_MAX - time.tv_nsec) / NS_PER_SECOND) {
        return IO_ERROR;
    }
    *now = (int64_t)time.tv_sec * NS_PER_SECOND + time.tv_nsec;
    return 0;
}

static unsigned ready_flags(uint32_t flags) {
    return (flags & EPOLLIN ? PYR_READY_READ : 0) |
           (flags & EPOLLOUT ? PYR_READY_WRITE : 0) |
           (flags & (EPOLLHUP | EPOLLRDHUP) ? PYR_READY_HANGUP : 0) |
           (flags & EPOLLERR ? PYR_READY_ERROR : 0);
}

int pyr_reactor_wait(const PyrReactor *reactor, PyrReady *events, size_t capacity,
                     int64_t deadline, size_t *count) {
    *count = 0;
    if (reactor->fd < 0 || capacity == 0 || capacity > PYR_REACTOR_CAPACITY || deadline < -1) {
        return VALUE_ERROR;
    }
    for (;;) {
        int timeout = -1;
        int64_t now;
        if (deadline >= 0) {
            if (pyr_reactor_now(&now) != 0) {
                return IO_ERROR;
            }
            int64_t left = deadline > now ? deadline - now : 0;
            int64_t ms = left / NS_PER_MILLISECOND + (left % NS_PER_MILLISECOND != 0);
            timeout = ms > INT_MAX ? INT_MAX : (int)ms;
        }
        struct epoll_event ready[PYR_REACTOR_CAPACITY];
        int size = epoll_wait(reactor->fd, ready, (int)capacity, timeout);
        if (size < 0) {
            if (errno == EINTR) {
                continue;
            }
            return IO_ERROR;
        }
        for (int i = 0; i < size; ++i) {
            uint64_t generation = ready[i].data.u64;
            if (slot_for(reactor, generation) >= 0) {
                events[(*count)++] = (PyrReady){generation, ready_flags(ready[i].events)};
            }
        }
        if (*count != 0 || timeout == 0) {
            return 0;
        }
    }
}

static int transfer_result(ssize_t length, int reading, PyrTransfer *out) {
    if (length < 0) {
        if (errno != EAGAIN && errno != EWOULDBLOCK) {
            return IO_ERROR;
        }
        out->state = PYR_TRANSFER_RETRY;
    } else if (reading && length == 0) {
        out->state = PYR_TRANSFER_EOF;
    } else if (length == 0) {
        return IO_ERROR;
    } else {
        *out = (PyrTransfer){PYR_TRANSFER_DATA, (size_t)length};
    }
    return 0;
}

int pyr_reactor_read(const PyrReactor *reactor, uint64_t generation, unsigned char *work,
                     size_t capacity, PyrTransfer *out) {
    *out = (PyrTransfer){PYR_TRANSFER_EMPTY, 0};
    int i = slot_for(reactor, generation);
    if (i < 0 || capacity > (size_t)PTRDIFF_MAX) {
        return VALUE_ERROR;
    }
    if (capacity == 0) {
        return 0;
    }
    ssize_t length;
    do {
        length = recv(reactor->slots[i].tcp->owner.fd, work, capacity, MSG_DONTWAIT);
    } while (length < 0 && errno == EINTR);
    return transfer_result(length, 1, out);
}

int pyr_reactor_write(const PyrReactor *reactor, uint64_t generation, const PyrBytes *bytes,
                      uint64_t start, PyrTransfer *out) {
    *out = (PyrTransfer){PYR_TRANSFER_EMPTY, 0};
    int i = slot_for(reactor, generation);
    if (i < 0 || start > bytes->length || bytes->length > (uint64_t)PTRDIFF_MAX) {
        return VALUE_ERROR;
    }
    PyrTcp *tcp = reactor->slots[i].tcp;
    if (tcp->write_closed) {
        return IO_ERROR;
    }
    if (start == bytes->length) {
        return 0;
    }
    ssize_t length;
    do {
        length = send(tcp->owner.fd, bytes->data + start, (size_t)(bytes->length - start),
                      MSG_DONTWAIT | MSG_NOSIGNAL);
    } while (length < 0 && errno == EINTR);
    return transfer_result(length, 0, out);
}

int pyr_native_tcp_read_into(int64_t out[2], int64_t port, PyrList *buffer, int64_t timeout_ms) {
    out[0] = PYR_TRANSFER_EMPTY;
    out[1] = 0;
    if (port <= 0 || port > UINT16_MAX || timeout_ms < 0 || timeout_ms > 60000
        || buffer->len > 64u * 1024u * 1024u) {
        return VALUE_ERROR;
    }
    if (buffer->len == 0) {
        return 0;
    }
    PyrTcp tcp = PYR_TCP_INIT;
    int status = pyr_io_tcp_connect(&tcp, port);
    if (status != 0) {
        return status;
    }
    PyrReactor reactor = PYR_REACTOR_INIT;
    uint64_t generation = 0;
    unsigned char *work = NULL;
    PyrTransfer transfer = {PYR_TRANSFER_RETRY, 0};
    status = pyr_reactor_open(&reactor);
    if (status == 0) {
        status = pyr_reactor_add(&reactor, &tcp, PYR_READY_READ, &generation);
    }
    if (status == 0) {
        int64_t now;
        status = pyr_reactor_now(&now);
        int64_t delay = timeout_ms * NS_PER_MILLISECOND;
        if (status == 0) {
            PyrReady event;
            size_t count;
            int64_t deadline = now <= INT64_MAX - delay ? now + delay : INT64_MAX;
            status = pyr_reactor_wait(&reactor, &event, 1, deadline, &count);
            if (status == 0 && count != 0) {
                work = malloc((size_t)buffer->len);
                status = work == NULL ? MEMORY_ERROR
                    : pyr_reactor_read(&reactor, generation, work, (size_t)buffer->len, &transfer);
            }
        }
    }
    if (generation != 0) {
        int removed = pyr_reactor_remove(&reactor, generation);
        if (removed != 0) {
            // Closing this owned epoll fd invalidates every remaining event.
            close(reactor.fd);
            reactor.fd = -1;
            tcp.owner.registered = 0;
        }
        if (status == 0) {
            status = removed;
        }
    }
    int reactor_closed = pyr_reactor_close(&reactor);
    int socket_closed = pyr_io_tcp_close(&tcp);
    if (status == 0) {
        status = reactor_closed != 0 ? reactor_closed : socket_closed;
    }
    if (status == 0) {
        if (transfer.state == PYR_TRANSFER_DATA) {
            memcpy(buffer->data, work, transfer.count);
        }
        out[0] = transfer.state;
        out[1] = (int64_t)transfer.count;
    }
    free(work);
    return status;
}
