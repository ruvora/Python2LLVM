print(..., repr(...), str(...))
print(... is Ellipsis, ... is ..., bool(...))
kind = type(...)
print(kind.__name__, kind.__module__)
print(kind() is ..., kind(Ellipsis) if False else 'no arguments')
print(hasattr(..., '__dict__'))
mapping = {...: 'native'}
print(mapping[Ellipsis], ... in mapping)
saved = Ellipsis
Ellipsis = 'rebound'
print(... is saved, Ellipsis)
try:
    kind(1)
except TypeError as error:
    print(error)
try:
    saved.value = 1
except AttributeError as error:
    print(error)
