from _operator import length_hint

for source in ([1, 2, 3], (4, 5), b'ab', 'é😀', range(4), {'a': 1, 'b': 2}):
    iterator = reversed(source)
    print(type(iterator).__name__, iter(iterator) is iterator, length_hint(iterator), list(iterator), length_hint(iterator))
print(type(reversed((1,))) is reversed, type(list.__reversed__).__name__)
print(list(reversed.__new__(reversed, (6, 7))))
value = [1, 2, 3]
iterator = reversed(value)
value.append(4)
print(next(iterator))
value[1] = 99
print(next(iterator), list(iterator))
value = [1, 2, 3]
iterator = reversed(value)
del value[1:]
print(length_hint(iterator), next(iterator, 'done'))
value.append(8)
print(next(iterator, 'still-done'))

class ListChild(list):
    def __len__(self):
        raise AssertionError('wrong len override')
    def __getitem__(self, index):
        raise AssertionError('wrong item override')
print(list(reversed(ListChild([10, 20]))))
class Explicit(ListChild):
    def __reversed__(self):
        return 42
print(reversed(Explicit()))
class Disabled(ListChild):
    __reversed__ = None
try:
    reversed(Disabled())
except TypeError as error:
    print(type(error).__name__, str(error))

events = []
class Sequence:
    def __len__(self):
        events.append('len')
        return 3
    def __getitem__(self, index):
        events.append(index)
        return index + 10
iterator = reversed(Sequence())
print(type(iterator).__name__, list(iterator), events)

entered = False
class Reenter:
    def __len__(self):
        return 3
    def __getitem__(self, index):
        global entered
        if not entered:
            entered = True
            print('inner', next(iterator))
        return index
iterator = reversed(Reenter())
print('outer', next(iterator), next(iterator), next(iterator, 'done'))
failure = ValueError('actual')
class Failed(Sequence):
    def __getitem__(self, index):
        raise failure
iterator = reversed(Failed())
try:
    next(iterator)
except ValueError as error:
    print(error is failure)
print(next(iterator, 'after-error'))

try:
    reversed()
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    reversed([], [])
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    reversed(sequence=[])
except TypeError as error:
    print(type(error).__name__, str(error))
print('reversed-ok')
