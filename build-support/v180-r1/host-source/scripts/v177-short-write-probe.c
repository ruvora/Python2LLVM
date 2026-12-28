/* Linux-only wire diagnostic for the reference profile verification. */
#define _GNU_SOURCE
#include <errno.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <unistd.h>

static _Atomic unsigned short_writes, aborted_streams;
static int abort_stream;
enum { WRITE_LIMIT = 11 };

__attribute__((constructor)) static void configure(void) {
    abort_stream = getenv("PYRUSTC_PROBE_ABORT_STREAM") != NULL;
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "pyrustc_short_write_probe %u %u\n",
            atomic_load(&short_writes), atomic_load(&aborted_streams));
}

static int stream_socket(int fd) {
    int kind;
    socklen_t size = sizeof kind;
    return getsockopt(fd, SOL_SOCKET, SO_TYPE, &kind, &size) == 0 && kind == SOCK_STREAM;
}

static int abort_chunk(const void *data, size_t size) {
    if (abort_stream && memmem(data, size, "first\n", 6) != NULL) {
        unsigned expected = 0;
        if (atomic_compare_exchange_strong(&aborted_streams, &expected, 1)) {
            errno = EPIPE;
            return 1;
        }
    }
    return 0;
}

static size_t limit_bytes(size_t size) {
    if (size <= WRITE_LIMIT) {
        return size;
    }
    atomic_fetch_add(&short_writes, 1);
    return WRITE_LIMIT;
}

ssize_t send(int fd, const void *data, size_t size, int flags) {
    if (stream_socket(fd)) {
        if (abort_chunk(data, size)) return -1;
        size = limit_bytes(size);
    }
    return syscall(SYS_sendto, fd, data, size, flags, NULL, 0);
}

ssize_t write(int fd, const void *data, size_t size) {
    if (stream_socket(fd)) {
        if (abort_chunk(data, size)) return -1;
        size = limit_bytes(size);
    }
    return syscall(SYS_write, fd, data, size);
}

static int prefix(const struct iovec *vector, size_t count, struct iovec *piece) {
    int have_first = 0;
    for (size_t i = 0; i < count; ++i) {
        if (vector[i].iov_len == 0) continue;
        if (abort_chunk(vector[i].iov_base, vector[i].iov_len)) return -1;
        if (!have_first) {
            *piece = vector[i];
            have_first = 1;
        }
    }
    if (have_first) piece->iov_len = limit_bytes(piece->iov_len);
    return have_first;
}

ssize_t writev(int fd, const struct iovec *vector, int count) {
    if (count > 0 && stream_socket(fd)) {
        struct iovec piece;
        int result = prefix(vector, (size_t)count, &piece);
        if (result < 0) return -1;
        if (result > 0) return syscall(SYS_writev, fd, &piece, 1);
    }
    return syscall(SYS_writev, fd, vector, count);
}

ssize_t sendmsg(int fd, const struct msghdr *message, int flags) {
    if (message->msg_control == NULL && stream_socket(fd)) {
        struct iovec piece;
        int result = prefix(message->msg_iov, message->msg_iovlen, &piece);
        if (result < 0) return -1;
        if (result > 0) {
            struct msghdr copy = *message;
            copy.msg_iov = &piece;
            copy.msg_iovlen = 1;
            return syscall(SYS_sendmsg, fd, &copy, flags);
        }
    }
    return syscall(SYS_sendmsg, fd, message, flags);
}
