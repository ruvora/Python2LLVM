events = []
def values():
    events.append('started')
    yield 1
    events.append('resumed')
    yield 2

g = values()
try:
    g.send(3)
except TypeError as error:
    print(error, events)
print(next(g), events)
original = ValueError('original')
try:
    g.throw(original)
except ValueError as error:
    print(error is original, error.args)
print(g.gi_frame is None, events)
try:
    next(g)
except StopIteration as error:
    print(error.value)

g = values()
print(g.close(), g.gi_frame is None, events)
g = values()
try:
    g.throw(original)
except ValueError as error:
    print(error is original, g.gi_frame is None, events)
g = values()
print(next(g), g.close(), g.gi_frame is None, events)

def pep479():
    yield 'ready'
    raise StopIteration('explicit stop')

g = pep479()
print(next(g))
try:
    next(g)
except RuntimeError as error:
    print(str(error), type(error.__cause__).__name__, error.__cause__.args)

def reentrant():
    yield running.send(None)

running = reentrant()
try:
    next(running)
except ValueError as error:
    print(error, running.gi_frame is None)

def unequal():
    a, b = yield 'unpack'
    yield a, b

g = unequal()
print(next(g))
try:
    g.send([1])
except ValueError as error:
    print(error, g.gi_frame is None)
