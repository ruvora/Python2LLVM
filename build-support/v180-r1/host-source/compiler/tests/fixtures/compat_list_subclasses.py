class Plain(list):
    pass
class Slotted(list):
    __slots__ = ('cache',)
class Empty(list):
    __slots__ = ()
value = Plain([1, 2, 3])
value.label = 42
print(type(value).__name__, isinstance(value, list), value, value.label, value.__dict__)
print(value[0], value[-1], type(value[:]).__name__, value[1:], value[::-1])
alias = value
value.append(4)
value[0] = 9
del value[1]
value[1:2] = [7, 8]
del value[-1:]
print(value, alias is value, value.label)
value += value
value *= 2
print(value, alias is value, value.label)
print(type(value + [0]).__name__, type(value * 1).__name__, (value * 1) is value)
print(value.count(9), value.index(7), 8 in value, value == list(value))
slotted = Slotted((1, 2))
slotted.cache = {'real': True}
slotted[:] = [3, 4, 5]
slotted.append(6)
print(slotted, slotted.cache, hasattr(slotted, '__dict__'))
print(hasattr(Empty(), '__dict__'), hasattr(Empty(), '__weakref__'))
value.__init__(value)
print(value, value.label)
events = []
class Source:
    def __iter__(self):
        events.append('iter')
        return iter((5, 6))
    def __len__(self):
        events.append('len')
        return 2
print(Plain(Source()), events)
class Override(list):
    def __len__(self):
        events.append('override.len')
        return 7
    def __iter__(self):
        events.append('override.iter')
        return iter((8, 9))
    def __getitem__(self, key):
        return super().__getitem__(key) + 10
    def __repr__(self):
        return 'custom<' + super().__repr__() + '>'
other = Override([1, 2])
print(len(other), bool(other), other[0], repr(other))
target = Plain()
target.extend(other)
print(target, events)
other += other
print(repr(other))
class Rich(list):
    __slots__ = ('total',)
    def __init__(self, a, b, *, label):
        self[:] = (a, b)
        self.total = a + b + label
rich = Rich(10, 20, label=12)
print(rich, rich.total)
class Index:
    def __index__(self):
        target.append(99)
        return 0
target.clear()
print(target[Index()], target)
print('list-layout-ok')
