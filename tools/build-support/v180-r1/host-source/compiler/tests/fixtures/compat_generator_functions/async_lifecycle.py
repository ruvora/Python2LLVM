events = []

async def values(start: int = 10) -> int:
    events.append('started')
    for step in (1, 2):
        received = yield start
        events.append(received)
        start += step
    return

def show(operation):
    try:
        operation.send(None)
    except StopIteration as result:
        print('value', result.value)
    except StopAsyncIteration:
        print('finished')

g = values()
frame = g.ag_frame
print(type(g).__name__, bool(values.__code__.co_flags & 512), bool(values.__code__.co_flags & 160))
print(g.ag_code is values.__code__, frame.f_code is values.__code__, g.ag_running, g.ag_await, events)
print(frame.f_locals['start'], values.__annotations__['start'] is int, values.__annotations__['return'] is int)
try:
    g.asend(1).send(None)
except TypeError as error:
    print(type(error).__name__)
operation = g.__anext__()
print(type(operation).__name__)
show(operation)
print(g.ag_frame is frame, g.ag_running, events)
show(g.asend('one'))
print(frame.f_locals['start'], events)
show(g.asend('two'))
print(g.ag_frame, g.ag_running, g.ag_await, events)
show(g.__anext__())
fresh = values(20)
show(fresh.aclose())
print(fresh.ag_frame, events)
