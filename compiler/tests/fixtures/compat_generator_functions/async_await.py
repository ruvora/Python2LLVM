events = []
marker = ['alias']

class Pause:
    def __init__(self, label):
        self.label = label
    def __await__(self):
        events.append('await ' + self.label)
        result = yield self.label
        events.append('resumed ' + self.label)
        return result

def build():
    current = 4
    class Owner:
        async def values(self):
            nonlocal current
            first = await Pause('first')
            current += 1
            received = yield first
            events.append(received)
            second = await Pause('second')
            yield second
        def state(self):
            return current
    return Owner()

owner = build()
g = owner.values()
frame = g.ag_frame
print(g.ag_code is owner.values.__func__.__code__, frame.f_code is g.ag_code)
print(g.ag_code.co_freevars, g.__qualname__, owner.state(), events)
first = g.__anext__()
print(first.send(None), type(g.ag_await).__name__, g.ag_running, g.ag_frame is frame)
print(events, owner.state())
try:
    first.send(marker)
except StopIteration as result:
    print(result.value is marker)
print(g.ag_await, g.ag_running, owner.state(), frame.f_locals['first'] is marker)
second = g.asend('sent')
print(second.send(None), g.ag_running, events)
try:
    second.send(marker)
except StopIteration as result:
    print(result.value is marker)
print(g.ag_await, g.ag_running, g.ag_frame is frame)
try:
    g.__anext__().send(None)
except StopAsyncIteration:
    print('finished', g.ag_frame, g.ag_running, events)
