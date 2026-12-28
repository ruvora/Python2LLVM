import itertools as tools
from itertools import count, repeat, chain, islice
import sys
print('provider', tools.__spec__.origin, 'itertools' in sys.builtin_module_names)
counter = count(1)
advance = counter.__next__
print('types', type(counter).__name__, type(counter).__module__, type(advance).__name__, iter(counter) is counter)
print('counter', advance(), advance(), advance(), repr(counter))
print('numbers', list(islice(count(start=2, step=3), 4)))
print('float', list(islice(count(1.25, 0.5), 3)))
print('bool', type(next(count(True))).__name__, type(next(count(True, 2))).__name__)
print('huge', list(islice(count(10**30, 2), 3)))
values = []
repeated = repeat(object=values, times=3)
first = next(repeated)
values.append(7)
print('repeat', first is values, next(repeated) is values, repeated.__length_hint__(), repr(repeated))
print('last', next(repeated), repeated.__length_hint__())
print('negative', list(repeat(1, -2)), repr(repeat('x', -2)))
events = []
class Logged:
    def __init__(self, name, values):
        self.name = name
        self.values = values
    def __iter__(self):
        events.append(self.name)
        return iter(self.values)
joined = chain(Logged('first', [1,2]), Logged('second', [3]))
print('chain-lazy', events)
print('chain-first', next(joined), events)
print('chain-rest', list(joined), events)
events = []
outer = chain.from_iterable(Logged('outer', [[1],[],[2,3]]))
print('outer-eager', events)
print('flatten', list(outer))
source = count()
print('slice', list(islice(source, 3, 8, 2)), next(source))
source = count()
print('reverse-bounds', list(islice(source, 5, 2)), next(source))
class Index:
    def __init__(self, number):
        self.number = number
    def __index__(self):
        events.append(self.number)
        return self.number
events = []
sliced = islice(Logged('iter', [0,1,2,3,4]), Index(1), Index(4), Index(2))
print('index-order', events, list(sliced))
class Fault:
    def __init__(self, values):
        self.values = values
        self.index = 0
    def __iter__(self):
        return self
    def __next__(self):
        index = self.index
        self.index += 1
        if index == 1:
            raise ValueError('fault')
        if index == 0:
            return self.values[0]
        if index == 2:
            return self.values[1]
        raise StopIteration
def attempt(iterator):
    try:
        return next(iterator)
    except ValueError:
        return 'error'
    except StopIteration:
        return 'stop'
inner = chain(Fault([1,2]), [3])
print('inner-errors', attempt(inner), attempt(inner), attempt(inner), attempt(inner), attempt(inner))
outer = chain.from_iterable(Fault([[1],[2]]))
print('outer-errors', attempt(outer), attempt(outer), attempt(outer), attempt(outer))
bad = chain([1], 42, [2])
print('bad-first', next(bad))
try:
    next(bad)
except TypeError as error:
    print('bad-iterable', str(error), attempt(bad))
sliced = islice(Fault([1,2]), 3)
print('slice-errors', attempt(sliced), attempt(sliced), attempt(sliced), attempt(sliced))
class BadIndex:
    def __index__(self):
        raise LookupError('discarded')
for index in [BadIndex(), -1, 10**30]:
    try:
        islice([], index)
    except ValueError as error:
        print('invalid-stop', str(error), error.__context__ is None)
try:
    islice([], 0, None, 0)
except ValueError as error:
    print('invalid-step', str(error))
try:
    count('x')
except TypeError as error:
    print('not-numeric', str(error))
try:
    repeat('x', None)
except TypeError as error:
    print('not-index', str(error))
print('identity', type(repeat(1)) is repeat, type(chain()) is chain, type(islice([], 0)) is islice)
