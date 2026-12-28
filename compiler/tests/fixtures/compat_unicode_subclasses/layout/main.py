import _weakref

class Plain(str):
    pass
class Empty(str):
    __slots__ = ()
class Named(str):
    __slots__ = ('field',)
class DictSlot(str):
    __slots__ = ('__dict__',)
class WeakSlot(str):
    __slots__ = ('__weakref__',)
class Both(str):
    __slots__ = ('field', '__dict__', '__weakref__')

for cls in [Plain, Empty, Named, DictSlot, WeakSlot, Both]:
    value = cls('한🙂')
    print('layout', type(value).__name__, str.__str__(value), hasattr(value, '__dict__'), hasattr(value, '__weakref__'))
    try:
        value.field = 42
        print('field', value.field)
        delattr(value, 'field')
        print('deleted field', hasattr(value, 'field'))
    except AttributeError as error:
        print('field error', str(error), error.name == 'field', error.obj is value)
    try:
        reference = _weakref.ref(value)
        print('weakref', reference() is value)
    except TypeError as error:
        print('weakref error', str(error))

both = Both('separate storage')
both.field = 'slot data'
both.extra = 'dict data'
saved = both.__dict__
saved['field'] = 'dictionary shadow'
print('slot precedence', both.field, both.__dict__ is saved, saved['field'], both.extra)
both.__dict__ = {'replacement': 5}
print('dictionary replace', both.field, both.replacement, hasattr(both, 'extra'), str.__str__(both))

class Ordinary:
    pass
class Mixed(str, Ordinary):
    pass
mixed = Mixed('mixed')
mixed.own = 7
print('mixed layout', isinstance(mixed, str), isinstance(mixed, Ordinary), str.__str__(mixed), mixed.own)
try:
    class Conflict(str, list):
        pass
except TypeError as error:
    print('layout conflict', str(error))

class Other(str):
    pass
value = Plain('retained')
value.own = 31
dictionary = value.__dict__
value.__class__ = Other
print('class changed', type(value).__name__, str.__str__(value), value.own, value.__dict__ is dictionary)
try:
    value.__class__ = str
except TypeError as error:
    print('immutable class rejected', str(error), type(value).__name__, str.__str__(value))

slot_events = []
class SlotName(str):
    def __iter__(self):
        slot_events.append('unexpected slot iteration')
        return iter('wrong')

slot_name = SlotName('field')
class ScalarSlot(str):
    __slots__ = slot_name
class TupleSlot(str):
    __slots__ = (slot_name,)
for cls in [ScalarSlot, TupleSlot]:
    obj = cls('loaded')
    obj.field = 19
    print('subtype slot name', cls.__name__, obj.field, type(cls.field.__name__).__name__, cls.field.__name__ is slot_name, slot_events)
