from types import MemberDescriptorType, GetSetDescriptorType
class Base:
    __slots__ = ('x', '__hidden', 'é')
class Child(Base):
    __slots__ = ('x', '__dict__', '__weakref__')
o = Child()
Base.x.__set__(o, 'base')
o.x = 'child'
setattr(o, '_Base__hidden', 17)
o.é = 23
print('storage', Base.x.__get__(o), o.x, o._Base__hidden, o.é)
o.__dict__['x'] = 'dictionary'
print('precedence', o.x, o.__dict__)
print('descriptors', type(Base.x) is MemberDescriptorType, type(Child.__dict__['__dict__']) is GetSetDescriptorType)
print('metadata', Base.x.__name__, Base.x.__qualname__, Base.x.__objclass__ is Base, Base.x.__doc__)
print('repr', repr(Base.x))
saved = Child.x
Child.x = 'class replacement'
print('replaced', o.x, saved.__get__(o))
saved.__set__(o, None)
print('none', saved.__get__(o))
saved.__delete__(o)
try:
    saved.__get__(o)
except AttributeError:
    print('deleted slot stays absent')
class Left(Base):
    __slots__ = ()
class Right(Base):
    __slots__ = ()
class Diamond(Left, Right):
    __slots__ = ()
d = Diamond()
d.x = 31
print('diamond', d.x)
class Duplicate:
    __slots__ = ('x', 'x')
f = Duplicate()
f.x = 42
print('duplicate', f.x, Duplicate.__slots__)
class Names:
    __slots__ = {'z': 'slot doc', 'á': None}
n = Names()
setattr(n, 'á', 'combining')
print('unicode', getattr(n, 'á'), Names.z.__doc__)
log = []
class SlotNames:
    def __iter__(self):
        log.append('iter')
        return iter(('field',))
    def __len__(self):
        log.append('len')
        return 1
class Iterated:
    __slots__ = SlotNames()
i = Iterated()
i.field = 71
print('iterable slots', log, i.field)
print('metadata aliases', Base.x.__name__ is Base.x.__name__, Base.x.__qualname__ is Base.x.__qualname__)
