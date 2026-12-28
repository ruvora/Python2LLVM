#ifndef PYR_NATIVE_IO_SUPPORT_H
#define PYR_NATIVE_IO_SUPPORT_H

#include "bytes_support.h"

typedef struct {
    int fd;
    unsigned owns;
    unsigned registered;
} PyrIoOwner;

typedef struct { PyrIoOwner owner; } PyrFile;
typedef struct { PyrIoOwner owner; unsigned write_closed; } PyrTcp;

enum PyrIoReadState { PYR_IO_EMPTY_REQUEST, PYR_IO_DATA, PYR_IO_EOF };

typedef struct {
    PyrBytes bytes;
    enum PyrIoReadState state;
} PyrIoRead;

#define PYR_FILE_INIT {{-1, 0, 0}}
#define PYR_TCP_INIT {{-1, 0, 0}, 0}

int pyr_io_file_open(PyrFile *file, const unsigned char *path, uint64_t length, int exclusive_write);
int pyr_io_file_read(PyrFile *file, int64_t offset, int64_t capacity, PyrIoRead *out);
int pyr_io_file_write(PyrFile *file, const PyrBytes *bytes, uint64_t start, uint64_t *written);
int pyr_io_file_close(PyrFile *file);

int pyr_io_tcp_connect(PyrTcp *socket, int64_t port);
int pyr_io_tcp_read(PyrTcp *socket, int64_t capacity, PyrIoRead *out);
int pyr_io_tcp_write(PyrTcp *socket, const PyrBytes *bytes, uint64_t start, uint64_t *written);
int pyr_io_tcp_finish_write(PyrTcp *socket);
int pyr_io_tcp_close(PyrTcp *socket);

/* Compiler a1 scopes a descriptor to one blocking operation. */
int pyr_native_io_read_file(PyrBytes *bytes, const unsigned char *path, uint64_t length,
                           int64_t offset, int64_t capacity);
int pyr_native_io_write_new_file(uint64_t *written, const unsigned char *path, uint64_t length,
                                const unsigned char *data, uint64_t data_length);
int pyr_native_io_tcp_exchange(PyrBytes *bytes, int64_t port, const unsigned char *data,
                               uint64_t length, int64_t capacity);

#endif
