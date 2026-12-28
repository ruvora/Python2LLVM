events = []
sentinel = StopIteration('same stop')
class Source:
    def __init__(self, values):
        self.values = values
        self.index = 0
    def __iter__(self):
        events.append('iter')
        return self
    def __next__(self):
        events.append('next')
        if self.index == len(self.values):
            raise StopIteration
        value = self.values[self.index]
        self.index += 1
        if value is sentinel:
            raise value
        return value
def pull(value):
    try:
        print('value', next(value))
    except Exception as error:
        print(type(error).__name__, str(error), getattr(error, 'value', None), error is sentinel)
def report(callback):
    try:
        callback()
    except Exception as error:
        print(type(error).__name__, str(error))
for kind in (enumerate, map, zip, filter):
    source = Source([sentinel, 5])
    if kind is map:
        value = kind(lambda x:x, source)
    elif kind is filter:
        value = kind(None, source)
    else:
        value = kind(source)
    print(type(value).__name__)
    pull(value)
    pull(value)
    pull(value)
value = map(None, Source([1,2]))
print('map deferred', events)
pull(value)
pull(value)
for kind in (map, zip):
    for a, b in [([1], []), ([], [1]), ([1,2], [3]), ([1], [2,3])]:
        if kind is map:
            value = kind(lambda *args:args, a, b, strict=True)
        else:
            value = kind(a, b, strict=True)
        print('strict', type(value).__name__)
        pull(value)
        pull(value)
class Reenter:
    def __init__(self):
        self.index = 0
    def __iter__(self):
        return self
    def __next__(self):
        self.index += 1
        if self.index == 1:
            print('nested enum', next(enumerated))
            return 'outer'
        if self.index == 2:
            return 'inner'
        raise StopIteration
enumerated = enumerate(Reenter(), 10)
print('outer enum', next(enumerated))
def callback(value):
    if value == 0:
        print('nested map', next(mapped))
    return value + 10
mapped = map(callback, [0,1,2])
print('outer map', next(mapped), next(mapped))
report(lambda: enumerate())
report(lambda: enumerate([], 0, 1))
report(lambda: enumerate([], bad=1))
report(lambda: enumerate([], iterable=[]))
report(lambda: map())
report(lambda: map(None))
report(lambda: map(None, [], bad=1))
report(lambda: zip(bad=1))
report(lambda: filter())
report(lambda: filter(None))
report(lambda: filter(None, [], 1))
report(lambda: filter(None, [], bad=1))

