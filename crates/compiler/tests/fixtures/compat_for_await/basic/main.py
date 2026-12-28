events = []
class Pause:
    def __init__(self, label): self.label = label
    def __await__(self):
        events.append(('await', self.label))
        value = yield self.label
        events.append(('resume', self.label))
        return value
class Items:
    def __init__(self, values): self.values = values; self.index = 0
    def __iter__(self): events.append('iter'); return self
    def __next__(self):
        events.append(('next', self.index))
        if self.index == len(self.values): raise StopIteration
        value = self.values[self.index]; self.index += 1
        return value

def acquire(label):
    events.append(('acquire', label))
    return Pause(label)

async def consume(mode):
    output = []
    try:
        for item in await acquire(mode):
            if item == 0: continue
            if mode == 'break' and item == 2: break
            if mode == 'return' and item == 2: return ('early', output)
            output.append(item)
        else:
            events.append(('else', mode))
    finally:
        events.append(('finally', mode))
    return output

for mode in ['normal','break','return','empty']:
    events.clear()
    c = consume(mode)
    print(c.send(None), events)
    values = [] if mode == 'empty' else [0,1,2,3]
    try:
        c.send(Items(values))
    except StopIteration as error:
        print(error.value, events, c.cr_frame is None, c.cr_await is None)

async def nested():
    output = []
    for left in await acquire('outer'):
        for right in await acquire('inner'):
            output.append((left,right))
        else:
            events.append(('inner else',left))
    else:
        events.append('outer else')
    return output

events.clear()
c = nested()
print(c.send(None), c.send([1,2]))
print(c.send([3,4]))
try:
    c.send([])
except StopIteration as error:
    print(error.value,events)

async def returning():
    try:
        for item in await acquire('return input'):
            return item
    finally:
        await Pause('return cleanup')

events.clear()
c = returning()
print(c.send(None), c.send([17]))
try:
    c.send(None)
except StopIteration as error:
    print(error.value,events)

async def exiting():
    try:
        for item in await acquire('exit input'):
            try:
                if item == 1: continue
                break
            finally:
                await Pause('body cleanup')
        else:
            events.append('unexpected else')
    finally:
        events.append('outer finally')
    return 'finished'

events.clear()
c = exiting()
print(c.send(None),c.send(Items([1,2,3])))
print(c.send(None))
try:
    c.send(None)
except StopIteration as error:
    print(error.value,events)
