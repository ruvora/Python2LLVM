from original_callable_generic_alias314 import _CallableGenericAlias
from types import GenericAlias

value = _CallableGenericAlias(list, ([int, str], float))
print(type(value).__name__, isinstance(value, GenericAlias), value.__origin__ is list)
print(value.__args__, value.__parameters__, value.__unpacked__)
print(repr(value), str(value))
print(GenericAlias.__repr__(value))
print(repr(_CallableGenericAlias(list, ([], int))))
print(repr(_CallableGenericAlias(list, (..., str))))
for args in ((), (int,), (int, int)):
    try:
        _CallableGenericAlias(list, args)
    except TypeError as error:
        print(type(error).__name__, str(error))
print('original-callable-generic-alias-ok')
