import errno
import sys

if sys.platform == 'win32':
    import nt as backend
else:
    import posix as backend

assert errno.errorcode[errno.EBADF] == 'EBADF'
assert isinstance(backend.strerror(errno.ENOENT), str)

path = sys.argv[0] + '.descriptor-data'
binary = backend.O_BINARY if sys.platform == 'win32' else 0
def error(action):
    try:
        action()
    except OSError as exc:
        print(type(exc).__name__, exc.errno)

error(lambda: backend.open(path, backend.O_RDONLY))
fd = backend.open(path, backend.O_RDWR | backend.O_CREAT | backend.O_EXCL | binary, 0o600)
try:
    print(type(fd).__name__, backend.write(fd, b'first\x00\xff'))
    print(backend.write(fd, memoryview(b'\r\nlast')))
    print(backend.lseek(fd, 0, 0), backend.read(fd, 7))
    print(backend.read(fd, 2), backend.read(fd, 100), backend.read(fd, 1))
    print(backend.lseek(fd, -4, 2), backend.read(fd, 4))
    print(backend.fstat(fd).st_size, backend.stat(fd).st_size)
    error(lambda: backend.open(path, backend.O_WRONLY | backend.O_CREAT | backend.O_EXCL))
finally:
    backend.close(fd)

error(lambda: backend.read(fd, 1))
again = backend.open(path, backend.O_WRONLY | backend.O_APPEND | binary)
try:
    print(backend.lseek(again, 0, 0), backend.write(again, bytearray(b'!')))
finally:
    backend.close(again)
print(backend.stat(path).st_size)

if sys.platform != 'win32':
    # The executable and this relative path share a unique scratch directory.
    slash = sys.argv[0].rfind('/')
    folder = backend.open(sys.argv[0][:slash], backend.O_RDONLY | backend.O_DIRECTORY)
    try:
        relative = backend.open(path[slash+1:], backend.O_RDONLY, dir_fd=folder)
        try:
            assert backend.read(relative, 5) == b'first'
        finally:
            backend.close(relative)
    finally:
        backend.close(folder)
else:
    text = backend.open(path + '.text', backend.O_RDWR | backend.O_CREAT | backend.O_EXCL)
    try:
        assert backend.write(text, b'\n') == 1
        assert backend.fstat(text).st_size == 2
        backend.lseek(text, 0, 0)
        assert backend.read(text, 10) == b'\n'
    finally:
        backend.close(text)

print(sys.getfilesystemencoding())
