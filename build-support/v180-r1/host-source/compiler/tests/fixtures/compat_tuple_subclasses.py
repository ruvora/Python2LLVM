class TupleValue(tuple):
    pass
class Empty(tuple):
    __slots__ = ()

base = (1, 2, 3)
value = TupleValue(base)
print(type(value).__name__, isinstance(value, tuple), tuple(value), value[0], value[-1])
print(type(value[:]).__name__, value[:] is value, value[1:], value[::-1])
print(type(value + (4,)).__name__, value + (4,), type(value * 1).__name__, value * 1 is value)
print(value * 2, 2 * value, value == base, value < (2,), value.count(2), value.index(3))
print(tuple(base) is base, tuple(value) is value, TupleValue(value) is value)
value.label = 42
print(value.__dict__, value.label)
old = value.__dict__
value.__dict__ = {'replacement': 7}
print(old, value.__dict__, value.replacement)
del value.__dict__
print(value.__dict__, old)
print(hasattr(Empty(base), '__dict__'), hasattr(Empty(base), '__weakref__'))
table = {value: 'tuple-key'}
print(table[base], table[TupleValue(base)], len({value, base, TupleValue(base)}))
class Rich(tuple):
    def __new__(cls, a, b):
        return super().__new__(cls, (a, b))
    def __init__(self, a, b):
        self.total = a + b
    @property
    def first(self):
        return self[0]
rich = Rich(20, 22)
rich.__dict__['first'] = 'shadow'
print(rich, rich.total, rich.first)
class Keyword(tuple):
    def __init__(self, iterable=(), *, label=4):
        self.label = label
keyword = Keyword((4, 5), label=8)
print(keyword, keyword.label, tuple.__new__(Keyword, (9,), label=3).__dict__)
events = []
class Override(tuple):
    def __len__(self):
        events.append('len')
        return 7
    def __iter__(self):
        events.append('iter')
        return iter((9, 8))
    def __getitem__(self, key):
        events.append(('get', key))
        return super().__getitem__(key) + 10
    def __repr__(self):
        return 'custom<' + super().__repr__() + '>'
other = Override((1, 2))
print(len(other), bool(other), other[1], repr(other))
print(tuple(other), events)
class Reflected:
    def __radd__(self, other):
        return 'actual-reflected-add'
    def __rmul__(self, other):
        return 'actual-reflected-mul'
print(value + Reflected(), value * Reflected())
class Plain:
    pass
class Mixed(Plain, tuple):
    pass
mixed = Mixed((4, 5))
mixed.label = 'mixed'
print(mixed, mixed.label, isinstance(mixed, Plain), hasattr(mixed, '__weakref__'))
class Unhashable(tuple):
    __hash__ = None
def errors(f):
    try:
        f()
    except Exception as error:
        print(type(error).__name__, str(error))
def bad_slots():
    class Bad(tuple):
        __slots__ = ('field',)
def bad_weak():
    class Bad(tuple):
        __slots__ = ('__weakref__',)
def bad_key():
    return {Unhashable((1,)): 2}
errors(bad_slots)
errors(bad_weak)
errors(bad_key)
errors(lambda: object.__new__(TupleValue))
errors(lambda: tuple.__new__(list))
errors(lambda: tuple(1, 2))
errors(lambda: tuple(iterable=(1, 2)))
print('tuple-layout-ok')
