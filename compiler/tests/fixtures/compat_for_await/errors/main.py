events = []
class Pause:
    def __await__(self):
        try:
            value = yield 'pending'
            return value
        finally:
            events.append('await done')
class BrokenIter:
    def __iter__(self):
        events.append('iter failed')
        raise ValueError('iter body')
class BrokenNext:
    def __iter__(self): events.append('iter ok'); return self
    def __next__(self): raise ValueError('next body')

async def consume():
    try:
        for item in await Pause():
            events.append(('body',item))
            if item == 1: raise ValueError('body failed')
        else:
            events.append('else')
    except ValueError as error:
        print('caught',str(error))
        await Pause()
    finally:
        events.append('finally')
    return 'done'

for value in [BrokenIter(), BrokenNext(), [1]]:
    events.clear()
    c = consume()
    print(c.send(None))
    print(c.send(value),events)
    try:
        c.send(None)
    except StopIteration as error:
        print(error.value,events)

events.clear()
c = consume()
print(c.send(None))
print(c.throw(ValueError('injected')),events)
try:
    c.send(None)
except StopIteration as error:
    print(error.value,events)

async def unpack():
    try:
        for left,right in await Pause():
            events.append((left,right))
    except ValueError as error:
        print('target',str(error))
    return 42

events.clear()
c = unpack()
print(c.send(None))
try:
    c.send([[1]])
except StopIteration as error:
    print(error.value,events)

events.clear()
c = consume()
print(c.send(None),c.close(),events,c.cr_frame is None,c.cr_await is None)

async def invalid_result():
    try:
        for item in await Pause():
            events.append('unexpected body')
    except TypeError as error:
        print('result',str(error))

for value in [None,17]:
    events.clear()
    c = invalid_result()
    print(c.send(None))
    try:
        c.send(value)
    except StopIteration as error:
        print(error.value,events)

async def invalid_await():
    try:
        for item in await 17:
            events.append('unexpected body')
    except TypeError as error:
        print('await',str(error))
c = invalid_await()
try:
    c.send(None)
except StopIteration as error:
    print(error.value)
