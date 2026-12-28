from types import FunctionType
log = []
class Globals(dict):
    def __missing__(self, key):
        log.append(("missing", key))
        if key == "token":
            return 41
        if key == "explode":
            raise ValueError("identity")
        raise KeyError(key)
namespace = Globals()
namespace["__builtins__"] = {"len": 17}
def read_token():
    return token
f = FunctionType(read_token.__code__, namespace)
print(log, f.__module__, f.__globals__ is namespace)
print(f(), log)
def fallback():
    return len
f = FunctionType(fallback.__code__, namespace)
print(f(), log)
def missing():
    return absent
f = FunctionType(missing.__code__, namespace)
try:
    f()
except NameError as error:
    print(type(error).__name__, error.name, log)
def explode():
    return explode
f = FunctionType(explode.__code__, namespace)
try:
    f()
except ValueError as error:
    print(type(error).__name__, str(error), log)
class Explicit(Globals):
    def __getitem__(self, key):
        log.append(("getitem", key))
        return super().__getitem__(key)
namespace = Explicit({"token": 99, "__name__": "explicit"})
f = FunctionType(read_token.__code__, namespace)
print(f.__module__, log)
print(f(), log)
