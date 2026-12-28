import types
from types import GenericAlias, UnionType, FunctionType
from annotationlib import ForwardRef

def plain():
    pass

print(type(plain) is FunctionType, FunctionType is types.LambdaType)
print(type(list[int]) is GenericAlias, type(int | str) is UnionType)
print(type(int | str).__name__, type(int | str).__module__)
print(repr(list[int]), repr(dict[str, int]), repr(tuple[int, ...]), repr(type[int]))
print(repr(GenericAlias(None, (int,))))
print(list[int].__origin__ is list, list[int].__args__ == (int,), list[int].__parameters__ == ())
print((int | str).__args__ == (int, str), (int | str).__origin__ is UnionType)
print((int | str) == (str | int), (int | int) is int, repr(int | None))
print(isinstance(1, int | str), isinstance('x', int | str), isinstance([], int | str))
print(list[int]() == [], dict[str, int]() == {}, tuple[int]() == ())
alias = list[int]
star = next(iter(alias))
print(type(iter(alias)).__name__, repr(star), star.__unpacked__, star.__origin__ is list)
print(type(list.__dict__['__class_getitem__']).__name__, list.__class_getitem__.__self__ is list)
print(repr(ForwardRef('X') | int))
try:
    isinstance([], list[int])
except TypeError as error:
    print(str(error))
try:
    alias.__parameters__ = ()
except AttributeError as error:
    print(str(error), error.name, error.obj is alias)
