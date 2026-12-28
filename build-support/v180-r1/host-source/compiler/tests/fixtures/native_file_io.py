import _io
import sys

if sys.platform == 'win32':
    from nt import fstat, open as fd_open
else:
    from posix import fstat, open as fd_open


class Path:
    def __init__(self, path):
        self.path = path

    def __fspath__(self):
        return self.path


path = Path(sys.argv[1])
opener_names = []


def opener(name, flags):
    opener_names.append(name is path)
    return fd_open(name, flags)


with _io.FileIO(path, 'w+b', opener=opener) as file:
    print(isinstance(file, _io._RawIOBase), file.name is path, opener_names == [True])
    print(file.mode, file.closefd, file.closed, file.readable(), file.writable(), file.seekable())
    print(file.write(b'A\x00B\r\n\xc3\xa9'), file.tell())
    print(file.seek(0), file.read(2), file.tell())
    file.seek(0)
    buffer = bytearray(5)
    view = memoryview(buffer)[1:4]
    print(file.readinto(view), list(buffer), file.readall())
    descriptor = file.fileno()
    borrowed = _io.FileIO(descriptor, 'r', closefd=False)
    print(borrowed.seek(0), borrowed.read(1), borrowed.closefd)
    borrowed.close()
    borrowed.close()
    print(borrowed.closed, fstat(descriptor).st_size)
print(file.closed)
try:
    fstat(descriptor)
except OSError as error:
    print(type(error).__name__, error.errno)
try:
    file.read(1)
except ValueError as error:
    print(type(error).__name__, str(error))

with _io.FileIO(path, 'a+') as appended:
    print(appended.mode, appended.tell(), appended.write(b'!'))
    appended.seek(0)
    print(appended.read(None))

with _io.FileIO(path) as readonly:
    try:
        readonly.write(b'x')
    except _io.UnsupportedOperation as error:
        print(type(error).__name__, str(error))
