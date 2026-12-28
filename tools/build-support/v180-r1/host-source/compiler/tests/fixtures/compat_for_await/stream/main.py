events = []
class Pause:
    def __await__(self):
        try:
            values = yield 'acquire values'
            return values
        finally:
            events.append('await finally')

async def stream():
    try:
        for item in await Pause():
            if item == 0: continue
            if item == 3: break
            yield item
        else:
            events.append('loop else')
    finally:
        events.append('stream finally')

g = stream()
step = g.__anext__()
print(step.send(None),type(g.ag_await).__name__)
try:
    step.send([0,1,2,3])
except StopIteration as error:
    print('yielded',error.value,g.ag_await,events)
step = g.__anext__()
try:
    step.send(None)
except StopIteration as error:
    print('yielded',error.value)
step = g.__anext__()
try:
    step.send(None)
except StopAsyncIteration:
    print('done',events,g.ag_frame is None)

events.clear()
g = stream()
step = g.__anext__()
print(step.send(None))
try:
    step.send([])
except StopAsyncIteration:
    print('empty',events,g.ag_frame is None)

events.clear()
g = stream()
step = g.__anext__()
print(step.send(None))
try:
    step.send([9,10])
except StopIteration as error:
    print('yielded',error.value)
try:
    g.aclose().send(None)
except StopIteration as error:
    print('closed',error.value,events,g.ag_frame is None,g.ag_await is None)
