async def produce():
    yield None
    yield 7

async def consume():
    iterator = aiter(produce())
    print(type(iterator).__name__)
    value = await anext(iterator)
    print('first', value)
    sentinel = ['fallback']
    value = await anext(iterator, sentinel)
    print('second', value is sentinel, value)
    value = await anext(iterator, sentinel)
    print('default identity', value is sentinel, value[0])

coroutine = consume()
try:
    coroutine.send(None)
except StopIteration:
    print('consumed')

events = []

class ReadyIterator:
    def __next__(self):
        events.append('next')
        return 99
    def send(self, value):
        events.append('send')
        return 7
    def throw(self, *args):
        events.append('throw')
        print('throw args', len(args))
        return 8
    def close(self):
        events.append('close')
        return 9

class Awaitable:
    def __await__(self):
        events.append('await')
        return ReadyIterator()

class Custom:
    def __anext__(self):
        events.append('anext')
        return Awaitable()

wrapper = anext(Custom(), 'default')
print(type(wrapper).__name__, iter(wrapper) is wrapper, wrapper.__await__() is wrapper)
print(next(wrapper), next(wrapper), wrapper.send(None))
print(wrapper.throw(), wrapper.close())
print(events)
