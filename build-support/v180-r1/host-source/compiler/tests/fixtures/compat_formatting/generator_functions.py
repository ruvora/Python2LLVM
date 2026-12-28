marker = ['return value']
def sequence(n=3):
    print('start', n)
    token = yield 'first'
    print('received', token)
    for value in [1, 2, 3]:
        if value == 2:
            continue
        yield value
    else:
        print('for else')
    value = 0
    while value < n:
        value += 1
        if value == 2:
            break
        yield value + 10
    else:
        print('must not run while else')
    return marker

g = sequence()
print(type(g).__name__, iter(g) is g, g.gi_running)
print(g.gi_code is sequence.__code__, bool(sequence.__code__.co_flags & 32))
frame = g.gi_frame
print(frame.f_locals['n'], frame.f_code is g.gi_code)
print(next(g), g.gi_frame is frame)
print(g.send('native'))
print(next(g), next(g))
try:
    next(g)
except StopIteration as error:
    print('returned', error.value is marker)
print(g.gi_frame is None, g.gi_running)

def outer():
    count = 0
    def values():
        nonlocal count
        while count < 3:
            count += 1
            yield count
    def read():
        return count
    return values, read

values, read = outer()
g = values()
print(read(), next(g), read(), list(g), read())
g = (lambda: (yield 'lambda'))()
print(next(g))
try:
    g.send(42)
except StopIteration as error:
    print('lambda return', error.value)

class Context:
    def __enter__(self):
        print('enter')
        return self
    def __exit__(self, kind, value, traceback):
        print('exit', kind is None)

def atomic_cleanup():
    for item in [1, 2, 3]:
        try:
            if item == 2:
                break
        finally:
            print('finally', item)
        yield item
    with Context():
        return 9
    yield 'unreachable'

g = atomic_cleanup()
print(next(g))
try:
    next(g)
except StopIteration as error:
    print('atomic return', error.value)
