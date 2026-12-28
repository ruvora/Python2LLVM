import pkg
import sys
import builtins
saved = builtins.__import__
def hook(name, globals, locals, fromlist, level):
    return pkg
builtins.__import__ = hook
try:
    from pkg import child
except ImportError as error:
    print(type(error).__name__, error.name, error.path == pkg.__file__)
print('pkg.child' in sys.modules)
sys.modules['pkg.child'] = None
from pkg import child
print(child is None)
sys.modules['pkg.child'] = 42
from pkg import child
print(child)
import pkg.child as alias
print(alias)
pkg.__all__ = ('child',)
try:
    from pkg import *
except AttributeError as error:
    print(type(error).__name__)
print('pkg.child' in sys.modules)
builtins.__import__ = saved
