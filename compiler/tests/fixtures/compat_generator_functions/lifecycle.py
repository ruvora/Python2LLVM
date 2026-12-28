events = []

def values(start: int, count=3) -> int:
    events.append('started')
    total = start
    for step in (1, 2, 3):
        received = yield total
        events.append(received)
        total += step
    return total

g = values(10)
print(type(g).__name__, bool(values.__code__.co_flags & 32), g.gi_code is values.__code__, events)
print(g.gi_frame.f_locals['start'], g.gi_frame.f_locals['count'])
print(values.__annotations__['start'] is int, values.__annotations__['return'] is int)
print(next(g), events)
print(g.send('one'), events)
print(g.send('two'), events)
try:
    g.send('three')
except StopIteration as stop:
    print('return', stop.value, events)
print(g.gi_frame, g.gi_running)
try:
    next(g)
except StopIteration as stop:
    print('closed', stop.value)

fresh = values(20)
try:
    fresh.send(1)
except TypeError as error:
    print(type(error).__name__)
print(next(fresh))
print(fresh.close(), fresh.gi_frame)
