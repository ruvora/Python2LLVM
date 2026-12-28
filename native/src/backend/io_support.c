#define _POSIX_C_SOURCE 200809L
#include "io_support.h"
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

enum { IO_ERROR = 7, MEMORY_ERROR = 8, VALUE_ERROR = 10 };
#define MAX_READ ((uint64_t)64 * 1024 * 1024)
#define MAX_PATH 4095
static const unsigned char empty[1];

_Static_assert(sizeof(PyrBytes) == 24, "V175 bytes ABI changed");
_Static_assert(sizeof(off_t) == sizeof(int64_t), "Linux x86-64 file offset required");

static PyrBytes empty_bytes(void) {
    return (PyrBytes){empty, 0, NULL};
}

static int available(const PyrIoOwner *owner) {
    return owner->owns && owner->fd >= 0;
}

static int valid_capacity(int64_t capacity) {
    return capacity >= 0 && (uint64_t)capacity <= MAX_READ;
}

static int close_owner(PyrIoOwner *owner) {
    if (owner->registered) {
        return IO_ERROR;
    }
    if (!available(owner)) {
        return 0;
    }
    int fd = owner->fd;
    owner->fd = -1;
    /* On Linux a non-EBADF close error consumes the descriptor. Never retry it. */
    int status = close(fd);
    owner->owns = 0;
    return status < 0 ? IO_ERROR : 0;
}

int pyr_io_file_open(PyrFile *file, const unsigned char *path, uint64_t length, int exclusive_write) {
    if (file->owner.owns || file->owner.registered || length == 0 || length > MAX_PATH
        || memchr(path, 0, (size_t)length) != NULL) {
        return VALUE_ERROR;
    }
    char name[MAX_PATH + 1];
    memcpy(name, path, (size_t)length);
    name[length] = '\0';
    int flags = exclusive_write ? O_WRONLY | O_CREAT | O_EXCL : O_RDONLY;
    int fd;
    do {
        fd = open(name, flags | O_CLOEXEC, 0600);
    } while (fd < 0 && errno == EINTR);
    if (fd < 0) {
        return IO_ERROR;
    }
    file->owner = (PyrIoOwner){fd, 1, 0};
    return 0;
}

static int read_owner(const PyrIoOwner *owner, int is_socket, int64_t offset,
                      int64_t capacity, PyrIoRead *out) {
    *out = (PyrIoRead){empty_bytes(), PYR_IO_EMPTY_REQUEST};
    if (!available(owner) || owner->registered) {
        return IO_ERROR;
    }
    if (!valid_capacity(capacity) || offset < 0) {
        return VALUE_ERROR;
    }
    if (capacity == 0) {
        return 0;
    }
    unsigned char *work = malloc((size_t)capacity);
    if (work == NULL) {
        return MEMORY_ERROR;
    }
    ssize_t count;
    do {
        count = is_socket ? recv(owner->fd, work, (size_t)capacity, 0)
            : pread(owner->fd, work, (size_t)capacity, (off_t)offset);
    } while (count < 0 && errno == EINTR);
    if (count <= 0) {
        free(work);
        if (count < 0) {
            return IO_ERROR;
        }
        out->state = PYR_IO_EOF;
        return 0;
    }
    *out = (PyrIoRead){{work, (uint64_t)count, work}, PYR_IO_DATA};
    return 0;
}

int pyr_io_file_read(PyrFile *file, int64_t offset, int64_t capacity, PyrIoRead *out) {
    return read_owner(&file->owner, 0, offset, capacity, out);
}

static int write_owner(const PyrIoOwner *owner, int is_socket, const PyrBytes *bytes,
                       uint64_t start, uint64_t *written) {
    *written = 0;
    if (!available(owner) || owner->registered) {
        return IO_ERROR;
    }
    if (start > bytes->length || bytes->length > (uint64_t)PTRDIFF_MAX) {
        return VALUE_ERROR;
    }
    if (start == bytes->length) {
        return 0;
    }
    size_t remaining = (size_t)(bytes->length - start);
    ssize_t count;
    do {
        count = is_socket ? send(owner->fd, bytes->data + start, remaining, MSG_NOSIGNAL)
            : write(owner->fd, bytes->data + start, remaining);
    } while (count < 0 && errno == EINTR);
    if (count <= 0) {
        return IO_ERROR;
    }
    *written = (uint64_t)count;
    return 0;
}

int pyr_io_file_write(PyrFile *file, const PyrBytes *bytes, uint64_t start, uint64_t *written) {
    return write_owner(&file->owner, 0, bytes, start, written);
}

int pyr_io_file_close(PyrFile *file) {
    return close_owner(&file->owner);
}

int pyr_io_tcp_connect(PyrTcp *tcp, int64_t port) {
    if (tcp->owner.owns || tcp->owner.registered || port <= 0 || port > UINT16_MAX) {
        return VALUE_ERROR;
    }
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        return IO_ERROR;
    }
    const struct sockaddr_in local = {.sin_family = AF_INET, .sin_port = htons((uint16_t)port),
                                      .sin_addr = {.s_addr = htonl(INADDR_LOOPBACK)}};
    if (connect(fd, (const struct sockaddr *)&local, sizeof(local)) < 0) {
        close(fd);
        return IO_ERROR;
    }
    *tcp = (PyrTcp){{fd, 1, 0}, 0};
    return 0;
}

int pyr_io_tcp_read(PyrTcp *tcp, int64_t capacity, PyrIoRead *out) {
    return read_owner(&tcp->owner, 1, 0, capacity, out);
}

int pyr_io_tcp_write(PyrTcp *tcp, const PyrBytes *bytes, uint64_t start, uint64_t *written) {
    if (tcp->write_closed) {
        *written = 0;
        return IO_ERROR;
    }
    return write_owner(&tcp->owner, 1, bytes, start, written);
}

int pyr_io_tcp_finish_write(PyrTcp *tcp) {
    if (!available(&tcp->owner) || tcp->owner.registered) {
        return IO_ERROR;
    }
    if (tcp->write_closed) {
        return 0;
    }
    if (shutdown(tcp->owner.fd, SHUT_WR) < 0) {
        return IO_ERROR;
    }
    tcp->write_closed = 1;
    return 0;
}

int pyr_io_tcp_close(PyrTcp *tcp) {
    return close_owner(&tcp->owner);
}

/* The first failing operation takes precedence over a subsequent close error. */
static int publish_read(PyrBytes *bytes, PyrIoRead read, int status, int closed) {
    if (status != 0 || closed != 0) {
        free(read.bytes.allocation);
        return status != 0 ? status : closed;
    }
    *bytes = read.bytes;
    return 0;
}

int pyr_native_io_read_file(PyrBytes *bytes, const unsigned char *path, uint64_t length,
                           int64_t offset, int64_t capacity) {
    *bytes = empty_bytes();
    if (!valid_capacity(capacity) || offset < 0) {
        return VALUE_ERROR;
    }
    PyrFile file = PYR_FILE_INIT;
    int status = pyr_io_file_open(&file, path, length, 0);
    if (status != 0) {
        return status;
    }
    PyrIoRead read;
    status = pyr_io_file_read(&file, offset, capacity, &read);
    return publish_read(bytes, read, status, pyr_io_file_close(&file));
}

static int write_all(PyrIoOwner *owner, int is_socket, const PyrBytes *bytes) {
    uint64_t sent = 0;
    while (sent < bytes->length) {
        uint64_t written;
        int status = write_owner(owner, is_socket, bytes, sent, &written);
        if (status != 0) {
            return status;
        }
        sent += written;
    }
    return 0;
}

int pyr_native_io_write_new_file(uint64_t *written, const unsigned char *path, uint64_t length,
                                const unsigned char *data, uint64_t data_length) {
    *written = 0;
    if (data_length > (uint64_t)PTRDIFF_MAX) {
        return VALUE_ERROR;
    }
    PyrFile file = PYR_FILE_INIT;
    int status = pyr_io_file_open(&file, path, length, 1);
    if (status != 0) {
        return status;
    }
    PyrBytes input = {data, data_length, NULL};
    status = write_all(&file.owner, 0, &input);
    int closed = pyr_io_file_close(&file);
    if (status != 0 || closed != 0) {
        return status != 0 ? status : closed;
    }
    *written = data_length;
    return 0;
}

int pyr_native_io_tcp_exchange(PyrBytes *bytes, int64_t port, const unsigned char *data,
                               uint64_t length, int64_t capacity) {
    *bytes = empty_bytes();
    if (!valid_capacity(capacity) || length > (uint64_t)PTRDIFF_MAX) {
        return VALUE_ERROR;
    }
    PyrTcp tcp = PYR_TCP_INIT;
    int status = pyr_io_tcp_connect(&tcp, port);
    if (status != 0) {
        return status;
    }
    const PyrBytes input = {data, length, NULL};
    status = write_all(&tcp.owner, 1, &input);
    if (status == 0) {
        status = pyr_io_tcp_finish_write(&tcp);
    }
    PyrIoRead read = {empty_bytes(), PYR_IO_EMPTY_REQUEST};
    if (status == 0) {
        status = pyr_io_tcp_read(&tcp, capacity, &read);
    }
    return publish_read(bytes, read, status, pyr_io_tcp_close(&tcp));
}
