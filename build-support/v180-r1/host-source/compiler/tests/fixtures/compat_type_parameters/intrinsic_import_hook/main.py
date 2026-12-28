import builtins
import sys
import generic_support
import returned
sys.modules['typing'] = generic_support
calls = []
original_import = builtins.__import__
def hook(name, hook_globals, hook_locals, fromlist, level):
    calls.append((name, hook_globals is globals(), hook_locals is hook_globals, type(fromlist).__name__, len(fromlist), level))
    return returned
builtins.__import__ = hook
class Cached[T]:
    pass
print(calls)
print(Cached.__bases__ == (generic_support.ExplicitUserBase,))
sys.modules['typing'] = None
try:
    class Stopped[T]:
        pass
except AttributeError as error:
    print(type(error).__name__, error.name, error.obj is None)
del sys.modules['typing']
try:
    class Absent[T]:
        pass
except KeyError as error:
    print(type(error).__name__, str(error))
builtins.__import__ = original_import
sys.modules['typing'] = generic_support
def define():
    class FromFunction[T]:
        pass
    return FromFunction
saved_globals_builtins = globals()['__builtins__']
changed = builtins.__dict__.copy()
changed['__import__'] = hook
globals()['__builtins__'] = changed
result = define()
globals()['__builtins__'] = saved_globals_builtins
print(len(calls), result.__bases__ == (generic_support.ExplicitUserBase,))
saved = globals().pop('__builtins__')
try:
    define()
except KeyError as error:
    print(type(error).__name__, str(error))
globals()['__builtins__'] = saved
missing = builtins.__dict__.copy()
missing.pop('__import__')
globals()['__builtins__'] = missing
try:
    define()
except KeyError as error:
    print(type(error).__name__, str(error))
globals()['__builtins__'] = saved
