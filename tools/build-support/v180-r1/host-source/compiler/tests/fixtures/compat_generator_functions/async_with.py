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
            events.append(('resumed', self.label))

class Manager:
    def __init__(self, name):
        self.name = name
    async def __aenter__(self):
        events.append(('enter', self.name))
        value = await Pause('enter ' + self.name)
        return value
    async def __aexit__(self, kind, value, traceback):
        events.append(('exit', self.name, kind.__name__ if kind is not None else None))
        value = await Pause('exit ' + self.name)
        return value

class Bomb:
    def __bool__(self):
        raise ValueError('nonexception exit result must not be tested')

def drive(coroutine, responses):
    pending = []
    for value in responses:
        try:
            pending.append(coroutine.send(value))
        except StopIteration as result:
            print('pending', pending)
            return result.value
    raise RuntimeError('unfinished native context fixture')

async def single(manager):
    async with manager as entered:
        events.append(('body', entered is marker))
        return entered

manager = Manager('saved')
c = single(manager)
frame = c.cr_frame
print(c.send(None), type(c.cr_await).__name__, frame.f_code is single.__code__)
saved_enter = Manager.__aenter__
saved_exit = Manager.__aexit__
Manager.__aenter__ = None
Manager.__aexit__ = None
print(c.send(marker), frame.f_locals['entered'] is marker, c.cr_frame is frame)
try:
    c.send(Bomb())
except StopIteration as result:
    print(result.value is marker)
Manager.__aenter__ = saved_enter
Manager.__aexit__ = saved_exit
print(c.cr_frame, c.cr_await, events)

async def nested():
    async with Manager('outer') as left, Manager('inner') as right:
        return left, right

events.clear()
left = ['left']
right = ['right']
result = drive(nested(), [None, left, right, False, False])
print(result[0] is left, result[1] is right, events)

async def controlled():
    for index in (1, 2):
        async with Manager(str(index)):
            events.append(('body', index))
            if index == 1:
                continue
            break
    return 'controlled'

events.clear()
print(drive(controlled(), [None, None, False, None, False]), events)

async def produced():
    async with Manager('generator') as entered:
        yield entered

events.clear()
g = produced()
frame = g.ag_frame
step = g.__anext__()
print(step.send(None), type(g.ag_await).__name__, g.ag_running)
try:
    step.send(marker)
except StopIteration as result:
    print(result.value is marker, g.ag_frame is frame, frame.f_code is produced.__code__)
print(g.ag_await, g.ag_running)
close = g.aclose()
print(close.send(None), type(g.ag_await).__name__, g.ag_running)
try:
    close.send(False)
except StopIteration as result:
    print('closed', result.value, g.ag_frame, g.ag_await, g.ag_running, events)
