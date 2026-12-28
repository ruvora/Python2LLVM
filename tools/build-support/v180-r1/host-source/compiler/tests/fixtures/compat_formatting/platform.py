import sys
if sys.platform == 'win32':
    import nt as backend
else:
    import posix as backend

print(backend.__name__ in sys.builtin_module_names)
print(backend.error is OSError, IOError is OSError, EnvironmentError is OSError)
print(isinstance(backend.getcwd(), str), isinstance(backend.getcwdb(), bytes))
print(isinstance(backend.environ, dict), isinstance(backend.listdir('.'), list))
info = backend.stat(sys.executable)
print(type(info).__module__, type(info).__name__, isinstance(info, tuple))
print(len(info), info.st_size > 0, info[6] == info.st_size)
print(info == tuple(info), info[:2] == tuple(info)[:2], info.st_size in info)
print(repr(info).startswith('os.stat_result(st_mode='))

class Path:
    def __fspath__(self):
        print('path')
        return sys.executable

class Follow:
    def __bool__(self):
        print('follow')
        return True

print(backend.stat(Path(), follow_symlinks=Follow()).st_size > 0)
try:
    backend.fspath(7)
except TypeError as error:
    print(str(error))
try:
    backend.stat('embedded\0path')
except ValueError as error:
    print(str(error))
try:
    backend.stat('_pyrustc_missing_os_fixture_79de1c41')
except OSError as error:
    print(type(error).__name__, error.errno, error.filename)
    print(isinstance(error, OSError), isinstance(error, Exception), error.__cause__ is None)

error = OSError(2, 'missing', 'sample')
print(type(error).__name__, error.args, error.filename, str(error))
error.args = ('changed',)
print(error.args, error.errno, error.filename, str(error))
error.filename = ['value']
print(error.filename, str(error))
