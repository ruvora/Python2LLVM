def target(x: int):
    return x
original = target.__annotate__
first = target.__annotations__
target.__annotate__ = None
print(target.__annotations__ is first)
target.__annotate__ = original
second = target.__annotations__
print(second is first, second['x'] is int)
target.__annotations__ = {'manual': 1}
print(target.__annotate__ is None, target.__annotations__)
target.__annotations__ = None
print(target.__annotate__, target.__annotations__)
def custom(format, /):
    return {'custom': format}
target.__annotate__ = custom
print(target.__annotations__, target.__annotations__ is target.__annotations__)
try:
    target.__annotate__ = 42
except TypeError as error:
    print(type(error).__name__, str(error))
def invalid(format):
    return 42
target.__annotate__ = invalid
try:
    target.__annotations__
except TypeError as error:
    print(type(error).__name__, str(error))
