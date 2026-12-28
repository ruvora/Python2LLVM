print(all([]), any([]), all([1, 'x']), any([0, '', None]))
events = []
class Truth:
    def __init__(self, value):
        self.value = value
    def __bool__(self):
        events.append(('bool', self.value))
        return self.value
class Items:
    def __iter__(self):
        events.append('iter')
        return self
    def __next__(self):
        events.append('next')
        return Truth(False)
    def __length_hint__(self):
        raise AssertionError('hint called')
print(all(Items()), events)
events.clear()
def values():
    try:
        events.append('start')
        yield Truth(True)
        events.append('later')
        yield Truth(False)
    finally:
        events.append('close')
g = values()
print(any(g), events)
print(next(g).value, events)
g.close()
print(events)
class Sequence:
    def __getitem__(self, index):
        events.append(('get', index))
        if index == 2:
            raise IndexError
        return True
events.clear()
print(all(Sequence()), events)
print(all(left == right for left in [1, 2] for right in [left]))
problem = KeyError('same')
class Broken:
    def __bool__(self):
        raise problem
try:
    all([Broken()])
except KeyError as error:
    print('same error', error is problem)
class StopTruth:
    def __bool__(self):
        raise StopIteration('truth error')
try:
    any([StopTruth()])
except StopIteration as error:
    print('truth stop', str(error))
class NoIteration:
    pass
class DisabledIteration:
    __iter__ = None
    def __getitem__(self, index):
        raise AssertionError('fallback must not run')
class InvalidIteration:
    def __iter__(self):
        return 1
for function in [all, any]:
    for args, keywords in [((), {}), (([], []), {}), ((), {'iterable': []}), ((NoIteration(),), {}), ((DisabledIteration(),), {}), ((InvalidIteration(),), {})]:
        try:
            function(*args, **keywords)
        except TypeError as error:
            print(function.__name__, str(error))
