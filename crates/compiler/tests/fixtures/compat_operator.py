import _operator as op
import sys
from _operator import index

print(op.__name__, op.__spec__.origin, '_operator' in sys.builtin_module_names)
print(type(index).__name__, index.__module__, index(True), type(index(True)).__name__)
print(index(1234567890123456789012345678901234567890))
for f in (op.add, op.sub, op.mul, op.truediv, op.floordiv, op.mod, op.pow,
          op.lshift, op.rshift, op.and_, op.or_, op.xor):
    print(f(7, 2))
print(op.abs(-17), op.neg(-17), op.pos(-17), op.inv(7), op.invert(7))
print(op.truth([]), op.not_([1]), op.is_none(None), op.is_not_none(False))
print(op.eq(2, 2.0), op.ne(2, 3), op.lt(2, 3), op.le(2, 2), op.gt(3, 2), op.ge(2, 2))
shared = []
print(op.is_(shared, shared), op.is_not(shared, []))
print(op.getitem('한글a', 1), op.getitem(b'\x00\xff', 1))
values = [1, 2, 1]
print(op.setitem(values, 1, 7), values)
print(op.delitem(values, 1), values)
print(op.contains(values, 1), op.countOf(values, 1), op.indexOf(values, 1))
tail = [3, 4]
print(op.iadd(values, tail) is values, values)
print(op.imul(values, 2) is values, values)
print(op.isub(5, 2), op.iand(7, 3), op.ior(5, 2), op.ixor(5, 2))
print(op.ipow(2, 5), op.ilshift(3, 2), op.irshift(12, 2))
print(op.itruediv(7, 2), op.ifloordiv(-7, 2), op.imod(-7, 2))

events = []
class Index:
    def __index__(self):
        events.append('index')
        return 9
class BadIndex:
    def __index__(self):
        return 'bad'
print(op.index(Index()), events)
class Left:
    def __add__(self, rhs):
        events.append('left.add')
        return NotImplemented
class Right:
    def __radd__(self, lhs):
        events.append('right.radd')
        return 41
print(op.add(Left(), Right()), events)
class Decision:
    def __bool__(self):
        events.append('decision.bool')
        return True
class Compared:
    def __eq__(self, other):
        events.append('compared.eq')
        return Decision()
sample = Compared()
print(type(op.eq(sample, object())).__name__)
print(op.countOf([sample, sample], object()), events)
print(op.countOf([sample], sample), events)
class Container:
    def __getitem__(self, key):
        events.append(('get', key))
        return key + 10
    def __setitem__(self, key, value):
        events.append(('set', key, value))
    def __delitem__(self, key):
        events.append(('del', key))
    def __contains__(self, key):
        events.append(('contains', key))
        return Decision()
c = Container()
print(op.getitem(c, 2), op.setitem(c, 3, 4), op.delitem(c, 5), op.contains(c, 6))
print(events)
class Hint:
    def __len__(self):
        events.append('len')
        raise TypeError('unavailable len')
    def __length_hint__(self):
        events.append('hint')
        return 4
class HintError:
    def __length_hint__(self):
        raise TypeError('unavailable hint')
class HintNotImplemented:
    def __length_hint__(self):
        return NotImplemented
print(op.length_hint(Hint(), Index()), events)
print(op.length_hint(HintError(), 8), op.length_hint(HintNotImplemented(), -4))
print(op.length_hint(object(), Index()), op.length_hint(values))
def target(a, *, value):
    return a + value
print(op.call(target, 20, value=22))
def errors(f):
    try:
        f()
    except Exception as error:
        print(type(error).__name__, str(error))
errors(lambda: op.index(1.5))
errors(lambda: op.index(BadIndex()))
errors(lambda: op.index())
errors(lambda: op.index(1, 2))
errors(lambda: op.add(1))
errors(lambda: op.add(a=1, b=2))
errors(lambda: op.length_hint())
errors(lambda: op.length_hint(1, 2, 3))
errors(lambda: op.indexOf([], 'absent'))
errors(lambda: op.call())
print('operator-ok')
