from itertools import chain, repeat, starmap
from _operator import add

events = []
class Source:
    def __iter__(self):
        events.append('source.iter')
        return iter([(1, 2), [3, 4], Arguments(), TupleArguments((7, 8))])
class Arguments:
    def __iter__(self):
        events.append('arguments.iter')
        return iter((5, 6))
    def __length_hint__(self):
        raise AssertionError('starmap tuple conversion must not request a length hint')
class TupleArguments(tuple):
    def __iter__(self):
        events.append('tuple-subtype.iter')
        return iter((9, 10))
def calculate(a, b):
    events.append(('call', a, b))
    return a + b
mapped = starmap(calculate, Source())
print(type(mapped).__name__, type(mapped) is starmap, iter(mapped) is mapped, type(mapped.__next__).__name__)
print(events)
print(next(mapped), events)
print(next(mapped), events)
print(next(mapped), events)
print(next(mapped), events)
print(next(mapped, 'stopped'))
print(tuple(starmap(add, ((20, 22), (3, 4)))))
print(tuple(chain(starmap(add, ((1, 2),)), repeat(7, 2))))
function_error = ValueError('actual-function-error')
def failing(a, b):
    if a == 1:
        raise function_error
    return a + b
mapped = starmap(failing, [(1, 2), (3, 4)])
try:
    next(mapped)
except ValueError as error:
    print('function-error', error is function_error)
print(next(mapped), next(mapped, 'stopped'))
source_error = ValueError('actual-source-error')
source_stop = StopIteration('actual-source-stop')
class Fault:
    def __init__(self):
        self.position = 0
    def __iter__(self):
        return self
    def __next__(self):
        p = self.position
        self.position += 1
        if p == 0:
            return (10, 1)
        if p == 1:
            raise source_error
        if p == 2:
            return 42
        if p == 3:
            return (20, 2)
        if p == 4:
            raise source_stop
        if p == 5:
            return (30, 3)
        raise StopIteration
mapped = starmap(add, Fault())
print(next(mapped))
try:
    next(mapped)
except ValueError as error:
    print('source-error', error is source_error)
try:
    next(mapped)
except TypeError as error:
    print('argument-error', str(error))
print(next(mapped))
try:
    next(mapped)
except StopIteration as error:
    print('source-stop', error is source_stop, error.value)
print(next(mapped), next(mapped, 'stopped'))
def reenter(value):
    if value == 1:
        return next(recursive) + 100
    return value
recursive = starmap(reenter, [(1,), (2,), (3,)])
print('reentry', next(recursive), next(recursive), next(recursive, 'stopped'))
print('empty-noncallable', next(starmap(None, []), 'stopped'))
def error(f):
    try:
        f()
    except Exception as error:
        print(type(error).__name__, str(error))
invalid = starmap(42, [42, (), (1,)])
error(lambda: next(invalid))
error(lambda: next(invalid))
error(lambda: next(invalid))
error(lambda: starmap(add))
error(lambda: starmap(add, [], []))
error(lambda: starmap(function=add, iterable=[]))
print('starmap-ok')
