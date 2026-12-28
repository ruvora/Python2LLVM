events = []
def value():
    events.append('evaluate')
    return target
type Alias = value()
target = str
print(events, Alias.__name__, Alias.__module__, type(Alias).__name__, type(Alias).__module__)
print(Alias.__type_params__)
print(Alias.__value__ is str, events)
target = int
print(Alias.__value__ is str, Alias.evaluate_value() is int, events)
print(Alias.evaluate_value.__name__, Alias.evaluate_value.__qualname__, Alias.evaluate_value.__code__.co_varnames, Alias.evaluate_value.__defaults__)
Alias.evaluate_value.__module__ = 'changed.module'
print(Alias.__module__)
try:
    Alias.evaluate_value(4)
except NotImplementedError as error:
    print(type(error).__name__, str(error))
type Recursive = Recursive
print(Recursive.__value__ is Recursive)
type Missing = not_defined
try:
    Missing.__value__
except NameError as error:
    print(type(error).__name__, error.name)
not_defined = int
print(Missing.__value__ is int)
try:
    Alias[int]
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    Alias.__name__ = 'forbidden'
except AttributeError as error:
    print(type(error).__name__)
