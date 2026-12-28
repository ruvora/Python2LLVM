events = []
def decorate(function):
    events.append('decorated')
    print(bool(function.__code__.co_flags & 32))
    return function

@decorate
def annotated(value: int=5):
    yield value
print(events, annotated.__defaults__, annotated.__annotations__['value'] is int)
print(next(annotated()))

def factory(initial):
    value = initial
    def generate():
        nonlocal value
        value = yield value
        yield value
    def read():
        return value
    return generate, read

generate, read = factory(3)
print(generate.__code__.co_freevars)
g = generate()
print(next(g), read())
print(g.send(8), read())

class Owner:
    def generate(self, value):
        yield self
        return value

owner = Owner()
method = owner.generate(7)
print(next(method) is owner, bool(Owner.generate.__code__.co_flags & 32))
try:
    next(method)
except StopIteration as stop:
    print(stop.value)

function = lambda value: (yield value)
g = function(4)
print(next(g), bool(function.__code__.co_flags & 32))
try:
    g.send(9)
except StopIteration as stop:
    print('lambda return', stop.value)
