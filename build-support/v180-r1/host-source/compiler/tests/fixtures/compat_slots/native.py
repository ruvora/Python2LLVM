from types import MemberDescriptorType
class D(dict):
    __slots__ = ('extra',)
d = D(answer=42)
d.extra = ['slot']
print('dict', d, d.extra, type(d).__name__, type(D.extra) is MemberDescriptorType)
try:
    d.__dict__
except AttributeError:
    print('dict subtype no attrs dict')
def getter(self):
    'getter doc'
    return 3
class P(property):
    __slots__ = ('__doc__', 'extra')
p = P(getter)
p.extra = 19
print('property', p.__doc__, p.extra, p.fget is getter, type(P.extra) is MemberDescriptorType)
q = p.getter(getter)
try:
    q.extra
except AttributeError:
    print('property clone slots fresh')
print('clone', type(q) is P, q.__doc__)
def method(cls, value):
    return cls.__name__, value
class CM(classmethod):
    __slots__ = ('extra',)
cm = CM(method)
cm.extra = 21
class Holder:
    run = cm
print('classmethod', Holder.run(5), cm.extra, cm.__func__ is method)
def plain(value):
    return value + 1
class SM(staticmethod):
    __slots__ = ('extra',)
sm = SM(plain)
sm.extra = 29
print('staticmethod', sm(7), sm.extra, sm.__func__ is plain)
class Ordinary:
    __slots__ = ('x',)
try:
    class Conflict(Ordinary, dict):
        __slots__ = ()
except TypeError as error:
    print('native layout conflict', str(error))
class AttrDict(dict):
    __slots__ = ('extra', '__dict__', '__weakref__')
a = AttrDict()
a.extra = 33
a.__dict__ = {'tag': 'actual dict'}
print('native dictionary replacement', a.extra, a.__dict__, a.tag)
del a.__dict__
print('native dictionary cleared', a.extra, a.__dict__)
