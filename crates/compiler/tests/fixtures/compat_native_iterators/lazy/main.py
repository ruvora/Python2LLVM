events = []
class Source:
    def __init__(self, name, values):
        self.name = name
        self.values = values
        self.index = 0
    def __iter__(self):
        events.append(('iter', self.name))
        return self
    def __next__(self):
        events.append(('next', self.name))
        if self.index == len(self.values):
            raise StopIteration
        value = self.values[self.index]
        self.index += 1
        return value
class Start:
    def __index__(self):
        events.append('start')
        return 2**100
class Strict:
    def __bool__(self):
        events.append('strict')
        return True

enumerated = enumerate(Source('e', [None, 5]), Start())
print(type(enumerated).__name__, type(enumerated).__module__, iter(enumerated) is enumerated, events)
print(next(enumerated), next(enumerated), next(enumerated, 'done'))
print(events)
print(enumerate[str].__origin__ is enumerate)
events.clear()
def callback(a, b):
    events.append(('callback', a, b))
    return a + b
mapped = map(callback, Source('a', [1,2]), Source('b', [10,20]), strict=Strict())
print(type(mapped).__name__, type(mapped).__module__, iter(mapped) is mapped, events)
print(list(mapped), events)
events.clear()
zipped = zip(Source('a', [1,2]), Source('b', [10,20]), strict=Strict())
print(type(zipped).__name__, type(zipped).__module__, iter(zipped) is zipped, events)
print(list(zipped), events)
events.clear()
filtered = filter(None, Source('f', [0, None, 2, '', 3]))
print(type(filtered).__name__, type(filtered).__module__, iter(filtered) is filtered, events)
print(list(filtered), events)
print(list(map(lambda value: None, [1,2])))
print(list(filter(bool, [0,1,None,2])))

