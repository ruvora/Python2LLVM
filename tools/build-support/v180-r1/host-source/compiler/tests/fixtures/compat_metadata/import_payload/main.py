import pkg
import builtins
try:
    from pkg import absent
except ImportError as error:
    print(type(error).__name__, error.name, error.path == pkg.__file__)
pkg.__name__ = 'renamed_package'
pkg.__file__ = 'virtual.py'
saved = builtins.__import__
def hook(name, globals, locals, fromlist, level):
    return pkg
builtins.__import__ = hook
try:
    from pkg import missing
except ImportError as error:
    print(type(error).__name__, error.name, error.path == pkg.__spec__.origin)
builtins.__import__ = saved
