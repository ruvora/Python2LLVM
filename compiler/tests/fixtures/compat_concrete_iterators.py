from _operator import length_hint

sources = (b'\x00\xff', [1, 2], (3, 4), 'ab', 'é😀')
for source in sources:
    iterator = iter(source)
    cls = type(iterator)
    print(cls.__name__, cls.__module__, cls.__bases__[0].__name__)
    print(type(cls.__iter__).__name__, type(cls.__next__).__name__, type(cls.__length_hint__).__name__)
    print(type(iterator.__iter__).__name__, iterator.__iter__.__self__ is iterator)
    print(iter(iterator) is iterator, iterator.__iter__() is iterator, iterator.__length_hint__())
    print(next(iterator), iterator.__next__(), length_hint(iterator))
    try:
        next(iterator)
    except StopIteration:
        print('stopped', type(iterator) is cls, iterator.__length_hint__())
    try:
        cls()
    except TypeError as error:
        print(type(error).__name__, str(error))
    try:
        type('Bad', (cls,), {})
    except TypeError as error:
        print(type(error).__name__, str(error))

value = [1]
iterator = iter(value)
print(next(iterator), length_hint(iterator))
value.append(2)
print(length_hint(iterator), next(iterator))
print(next(iterator, 'done'))
value.append(3)
print(next(iterator, 'still-done'), length_hint(iterator))
print(type(iter('')).__name__, type(iter('ascii')).__name__, type(iter('é')).__name__)

class Sequence:
    def __getitem__(self, index):
        if index >= 3:
            raise IndexError(index)
        return index + 10
    def __len__(self):
        return 3
iterator = iter(Sequence())
print(type(iterator).__name__, iterator.__length_hint__(), next(iterator), iterator.__length_hint__())
print(list(iterator), iterator.__length_hint__())

class NoLength:
    def __getitem__(self, index):
        raise IndexError(index)
iterator = iter(NoLength())
print(iterator.__length_hint__() is NotImplemented, length_hint(iterator, 8))
class BadLength(NoLength):
    def __len__(self):
        raise TypeError('no length')
iterator = iter(BadLength())
try:
    iterator.__length_hint__()
except TypeError as error:
    print(type(error).__name__, str(error), length_hint(iterator, 9))

iterator = iter([])
try:
    iterator.extra = 1
except AttributeError as error:
    print(type(error).__name__, error.name, error.obj is iterator)
try:
    iterator.__next__ = None
except AttributeError as error:
    print(type(error).__name__, str(error))
print('concrete-iterators-ok')
