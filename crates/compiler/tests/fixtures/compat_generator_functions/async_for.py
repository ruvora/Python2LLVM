events = []
marker = ['alias']

class Pause:
    def __init__(self, label):
        self.label = label
    def __await__(self):
        events.append(('pause', self.label))
        try:
            value = yield self.label
            return value
        finally:
            events.append(('cleanup', self.label))

class Items:
    def __init__(self, limit):
        self.limit = limit
        self.index = 0
    def __aiter__(self):
        events.append('aiter')
        return self
    async def __anext__(self):
        if self.index == self.limit:
            raise StopAsyncIteration
        index = self.index
        self.index += 1
        value = await Pause(index)
        return value

async def consume(limit, stop=False):
    result = []
    async for item in Items(limit):
        if item == 'skip':
            continue
        result.append(item)
        if stop:
            break
    else:
        events.append('else')
    return result

c = consume(3)
frame = c.cr_frame
print(c.send(None), type(c.cr_await).__name__, c.cr_frame is frame, frame.f_code is consume.__code__)
print(c.send(marker), frame.f_locals['item'] is marker)
print(c.send('skip'))
try:
    c.send('last')
except StopIteration as result:
    print(result.value[0] is marker, result.value[1])
print(c.cr_frame, c.cr_await, events)

events.clear()
c = consume(9, True)
print(c.send(None))
try:
    c.send(marker)
except StopIteration as result:
    print(result.value[0] is marker)
print(events)
events.clear()
c = consume(0)
try:
    c.send(None)
except StopIteration as result:
    print(result.value, events)

events.clear()
c = consume(3)
print(c.send(None), c.close(), c.cr_frame, events)

async def produce():
    async for item in Items(2):
        yield item
    else:
        events.append('producer else')

events.clear()
g = produce()
frame = g.ag_frame
step = g.__anext__()
print(step.send(None), type(g.ag_await).__name__, g.ag_running, g.ag_frame is frame)
try:
    step.send(marker)
except StopIteration as result:
    print(result.value is marker)
print(g.ag_code is produce.__code__, frame.f_code is g.ag_code, g.ag_await, g.ag_running)
step = g.asend(None)
print(step.send(None))
try:
    step.send('last')
except StopIteration as result:
    print(result.value)
try:
    g.__anext__().send(None)
except StopAsyncIteration:
    print('finished', g.ag_frame, g.ag_await, g.ag_running, events)

class Wrapped:
    def __aiter__(self):
        self.generator = produce()
        return self.generator

wrapped = Wrapped()
async def nested():
    result = []
    async for item in wrapped:
        result.append(item)
    return result

events.clear()
c = nested()
print(c.send(None), type(c.cr_await).__name__, type(wrapped.generator.ag_await).__name__)
print(c.send(marker))
try:
    c.send('wrapped last')
except StopIteration as result:
    print(result.value[0] is marker, result.value[1])
print(c.cr_frame, wrapped.generator.ag_frame, events)

async def early():
    try:
        async for item in Items(9):
            return item
    finally:
        events.append('outer finally')

events.clear()
c = early()
print(c.send(None))
try:
    c.send(marker)
except StopIteration as result:
    print(result.value is marker, events)

async def nested_empty():
    result = []
    for outer in (1, 2):
        async for item in Items(0):
            pass
        else:
            result.append(outer)
            continue
        result.append('unreachable')
    return result

c = nested_empty()
try:
    c.send(None)
except StopIteration as result:
    print(result.value)
