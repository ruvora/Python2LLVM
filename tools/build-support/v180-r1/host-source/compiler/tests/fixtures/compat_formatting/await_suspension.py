events = []
marker = ['native alias']
class Pause:
    def __init__(self, label):
        self.label = label
    def __await__(self):
        events.append('await ' + self.label)
        value = yield self.label
        events.append('resumed ' + self.label)
        return value

async def child():
    events.append('child start')
    value = await Pause('child pause')
    events.append('child end')
    return value

async def parent():
    events.append('parent start')
    value = await child()
    events.append('parent end')
    return value

c = parent()
frame = c.cr_frame
print(events, c.cr_running, c.cr_suspended, c.cr_await)
print(c.send(None))
child_coro = c.cr_await
print(type(child_coro).__name__, type(child_coro.cr_await).__name__)
print(c.cr_frame is frame, c.cr_running, c.cr_suspended, child_coro.cr_suspended)
print(events)
try:
    c.send(marker)
except StopIteration as error:
    print(error.value is marker)
print(c.cr_frame is None, c.cr_await, c.cr_suspended, events)
print(child_coro.cr_frame is None, child_coro.cr_await)

async def repeated():
    values = []
    for item in ['a', 'b']:
        value = await Pause(item)
        values.append(value)
    return values

c = repeated()
print(c.send(None))
print(c.send(11))
try:
    c.send(22)
except StopIteration as error:
    print(error.value)

class DirectIterator:
    def __await__(self):
        print('acquire direct')
        return self
    def __next__(self):
        print('next direct')
        return 'direct pause'
    def send(self, value):
        print('send direct', value is marker)
        raise StopIteration(value)

async def direct():
    return await DirectIterator()

c = direct()
print(c.send(None), type(c.cr_await).__name__)
try:
    c.send(marker)
except StopIteration as error:
    print(error.value is marker)
