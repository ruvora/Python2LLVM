items = [0, 1, 2, 3, 4, 5]
alias = items
items[1:3] = [8, 9, 10]
print(items, alias is items)
items[5:2] = (7,)
print(items)
items[::-2] = (21, 22, 23, 24)
print(items)
items[:] = items
print(items)
items[::-1] = items
print(items)
del items[1:6:2]
print(items)
del items[::-2]
print(items)
items[10**50:-(10**50)] = '한🙂'
print(items)
del items[:]
print(items)

events = []
items = [1, 2, 3]
class Bound:
    def __init__(self, label, value):
        self.label = label
        self.value = value
    def __index__(self):
        events.append(self.label)
        if self.label == 'start':
            items.append(4)
        return self.value

class Values:
    def __init__(self):
        self.position = 0
    def __iter__(self):
        events.append('iter')
        return self
    def __length_hint__(self):
        events.append('hint')
        items.append(5)
        return 2
    def __next__(self):
        events.append('next')
        if self.position == 2:
            raise StopIteration
        self.position += 1
        return self.position + 7

def mark(label, value):
    events.append(label)
    return value

mark('receiver', items)[mark('lower', Bound('start', -2)):mark('upper', Bound('stop', 99)):mark('stride', Bound('step', 1))] = mark('rhs', Values())
print(events)
print(items)
events.clear()
del items[Bound('start', -2):Bound('stop', 99):Bound('step', 1)]
print(events, items)

items = [1, 2]
root = []
root[:] = [root, root, None, None]
print(root[0] is root, root[1] is root, root[2:])

class MutatingFailure:
    def __iter__(self):
        items.append(3)
        return self
    def __next__(self):
        raise ValueError('original failure')

try:
    items[:] = MutatingFailure()
except ValueError as error:
    print(error, items)

for value in [3, None]:
    try:
        items[:] = value
    except TypeError as error:
        print(error)
try:
    items[::2] = [8, 9, 10]
except ValueError as error:
    print(error, items)
try:
    items[::0] = Values()
except ValueError as error:
    print(error)
try:
    items[1.5:] = [9]
except TypeError as error:
    print(error)

# Exercise clipping, reverse traversal, empty ranges, and replacement-size
# errors through compiled source, rather than reproducing the implementation.
for start in [None, -20, -3, 0, 2, 20]:
    for stop in [None, -20, -2, 0, 3, 20]:
        for step in [None, -3, -1, 1, 2, 20]:
            items = [0, 1, 2, 3, 4]
            try:
                items[start:stop:step] = [8, 9]
                print(start, stop, step, items)
            except ValueError as error:
                print(start, stop, step, str(error), items)
            items = [0, 1, 2, 3, 4]
            del items[start:stop:step]
            print(items)
class BadIndex:
    def __index__(self):
        return 'bad'
try:
    del items[BadIndex():]
except TypeError as error:
    print(error)
try:
    (1, 2)[:] = [3]
except TypeError as error:
    print(error)

class IterTypeError:
    def __iter__(self):
        raise TypeError('must be replaced')
try:
    items[:] = IterTypeError()
except TypeError as error:
    print(error)
