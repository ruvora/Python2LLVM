import sys
import builtins
if False:
    import unused_missing
    import pkg.absent
def uncalled():
    import uncalled_missing
print('unused_missing' in sys.modules, 'uncalled_missing' in sys.modules)
try:
    import actual_missing_for_compat
except ModuleNotFoundError as error:
    print(type(error).__name__, error.name, error.path)
try:
    from pkg import absent
except ImportError as error:
    print(type(error).__name__)
sys.modules['pkg.absent'] = None
try:
    from pkg import absent
except ModuleNotFoundError as error:
    print(type(error).__name__, error.name, error.path)
try:
    import pkg.broken
except ModuleNotFoundError as error:
    print(type(error).__name__, error.name, error.path)
saved_import = builtins.__import__
def hook(name, globals, locals, fromlist, level):
    if name == 'custom_missing':
        print(name, fromlist, level)
        return 42
    return saved_import(name, globals, locals, fromlist, level)
builtins.__import__ = hook
import custom_missing as overridden
print(overridden)
builtins.__import__ = saved_import
sys.modules['cached_missing'] = sys
import cached_missing as cached
print(cached is sys)
