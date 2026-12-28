from types import GenericAlias
from _weakref import ref

class Plain(GenericAlias):
    pass
class Slotted(GenericAlias):
    __slots__ = ('tag',)
class Empty(GenericAlias):
    __slots__ = ()
for cls in (Plain, Slotted, Empty):
    value = cls(list, (int, str))
    print(type(value).__name__, isinstance(value, GenericAlias), value.__class__ is cls)
    print(value.__origin__ is list, value.__args__, value.__parameters__, value.__unpacked__, repr(value))
    print(type(value.__dict__).__name__, ref(value)() is value)
    try:
        dictionary = object.__getattribute__(value, '__dict__')
        print(type(dictionary).__name__)
    except AttributeError:
        print('no physical dict')
    try:
        value.tag = 42
        print(object.__getattribute__(value, 'tag'))
    except AttributeError:
        print('no physical tag')
    try:
        value.tag
    except AttributeError:
        print('forwarded missing tag')

value = Plain(list, int)
value.extra = 7
print(object.__getattribute__(value, 'extra'), 'extra' in object.__getattribute__(value, '__dict__'))
value.__dict__ = {'changed': True}
print(object.__getattribute__(value, 'changed'), type(value.__dict__).__name__)
print(type(GenericAlias.__origin__).__name__, type(GenericAlias.__args__).__name__)
print(type(GenericAlias.__parameters__).__name__, type(GenericAlias.__getattribute__).__name__)
try:
    value.__origin__ = dict
except AttributeError as error:
    print(type(error).__name__, str(error))
try:
    value.__parameters__ = ()
except AttributeError as error:
    print(type(error).__name__, str(error))

class Custom(GenericAlias):
    __slots__ = ()
    def __new__(cls, origin, args):
        return super().__new__(cls, origin, args)
    def __repr__(self):
        return 'custom<' + super().__repr__() + '>'
    def __call__(self, value):
        return value + 1
    def marker(self):
        return 99
value = Custom(list, int)
print(repr(value), str(value), value(41), object.__getattribute__(value, 'marker')())
try:
    value.marker()
except AttributeError:
    print('method name forwarded')
class Raw(Plain):
    def __getattribute__(self, name):
        return object.__getattribute__(self, name)
value = Raw(list, int)
value.extra = 8
print(value.extra, type(value.__dict__).__name__)
class Property(GenericAlias):
    @property
    def __args__(self):
        return ('override',)
value = Property(list, int)
print(value.__args__)
class Initialized(GenericAlias):
    def __init__(self, origin, args):
        self.record = 42
value = Initialized(list, int)
print(object.__getattribute__(value, 'record'))
try:
    Plain(list, args=int)
except TypeError as error:
    print(type(error).__name__, str(error))
print('generic-alias-subclasses-ok')
