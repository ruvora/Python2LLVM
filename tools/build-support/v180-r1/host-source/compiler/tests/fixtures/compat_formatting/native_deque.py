from _collections import deque, _deque_iterator, _deque_reverse_iterator

d = deque((1, 2, 3), maxlen=3)
print(deque.__module__, deque.__name__, type(deque.maxlen).__name__)
print(d, d.maxlen, len(d), bool(d), type(iter(d)) is _deque_iterator)
print(type(reversed(d)) is _deque_reverse_iterator, list(reversed(d)))
d.appendleft(0)
d.append(4)
print(d, d[0], d[-1])
d[-1] = 5
del d[1]
d.insert(1, 8)
print(d.pop(), d.popleft(), d)
d.extendleft((6, 7))
d.extend(d)
print(d)
d.rotate(-1)
print(d)
d.reverse()
print(d, d.copy().maxlen, d.copy() is d)
d.remove(7)
print(d)

def error(action):
    try:
        print(action())
    except Exception as exc:
        print(type(exc).__name__, str(exc))

iterator = iter(d)
print(iterator.__length_hint__(), next(iterator))
d.append(11)
print(iterator.__length_hint__())
error(lambda: next(iterator))
print(iterator.__length_hint__())
error(lambda: next(iterator))

iterator = iter(d)
d[0] = 13
print(next(iterator))
d.reverse()
print(list(iterator))
iterator = iter(deque([1]))
print(next(iterator), next(iterator, 'done'))

def values():
    print('produce')
    yield 41

empty = deque(maxlen=0)
i = iter(empty)
empty.extend(values())
print(next(i, 'empty'), empty)
empty.append(42)
error(lambda: next(i))
error(empty.pop)
error(lambda: empty.insert(0, 1))
error(lambda: deque(maxlen=-1))
error(lambda: deque(maxlen=10**40))
error(lambda: deque(maxlen='bad'))
error(lambda: d[0:1])
error(lambda: d.remove(999))

cycle = deque()
cycle.append(cycle)
print(cycle)
cycle.clear()
print(cycle, bool(cycle))
