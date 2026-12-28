from types import FunctionType

token = "old"
def original(a=7, *, key=11):
    "source doc"
    return a, key, token

code = original.__code__
original.__doc__ = "mutated doc"
original.__name__ = "mutated name"
original.__qualname__ = "mutated qualname"
original.__defaults__ = (99,)
namespace = {"token": "new", "__name__": 17}
defaults = (9,)
keywords = {"key": 13}
name = "renamed"
copied = FunctionType(code, namespace, name, defaults, None, keywords)
print(copied(), copied.__name__, copied.__qualname__, copied.__doc__, copied.__module__)
print(copied.__name__ is name, copied.__globals__ is namespace, copied.__defaults__ is defaults, copied.__kwdefaults__ is keywords, copied.__code__ is code)
print(copied.__qualname__ is code.co_qualname, "__builtins__" not in namespace, copied.__annotations__, copied.__annotate__, copied.__type_params__)
namespace["token"] = "changed"
keywords["key"] = 15
print(copied())
def first_len(value):
    return 5
def later_len(value):
    return 6
def builtin_user():
    return len([])
mapping = {"len": first_len}
g = {"__builtins__": mapping}
f = FunctionType(builtin_user.__code__, g)
g["__builtins__"] = {"len": later_len}
print(f(), f.__builtins__ is mapping)
mapping["len"] = later_len
print(f())
invalid = FunctionType(builtin_user.__code__, {"__builtins__": None})
try:
    invalid()
except TypeError as error:
    print(type(error).__name__, str(error))
