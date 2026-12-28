events = []
class Pause:
    def __init__(self, name, result):
        self.name = name
        self.result = result
    def __await__(self):
        events.append(('await', self.name))
        sent = yield self.name
        events.append(('resume', self.name, sent))
        return self.result

def mark(name, value):
    events.append(name)
    return value

def collect(*args, **kwargs):
    events.append('call')
    return args, kwargs

class Holder:
    value = 17
    @property
    def action(self):
        events.append('callee')
        return collect
holder = Holder()

def run(coroutine):
    labels = []
    try:
        label = coroutine.send(None)
        while True:
            labels.append(label)
            label = coroutine.send('sent')
    except StopIteration as done:
        print(done.value, labels, events, coroutine.cr_frame is None, coroutine.cr_await is None)
    events.clear()

async def call_order():
    return holder.action(mark('first', 1), await Pause('middle', 2), mark('third', 3),
                         a=mark('keyword a', 4), b=await Pause('keyword b', 5))
run(call_order())

async def original_append():
    result = []
    for item in [1, 2, 3]:
        result.append(await Pause(item, item * 2))
    return result
run(original_append())

async def nested_await():
    return await Pause('outer', await Pause('inner', 23))
run(nested_await())

async def callable_after_await():
    return (await Pause('function', collect))(mark('argument', 4))
run(callable_after_await())

async def values():
    a = (await Pause('object', holder)).value
    b = mark('sequence', [10, 20])[await Pause('index', 1)]
    c = mark('left', 3) + await Pause('right', 4)
    d = -(await Pause('negative', 5))
    e = (mark('tuple first', 6), await Pause('tuple second', 7))
    f = [await Pause('list first', 8), mark('list second', 9)]
    g = (captured := await Pause('assignment', 11))
    return a, b, c, d, e, f, g, captured
run(values())

class Truth:
    def __init__(self, name, value): self.name = name; self.value = value
    def __bool__(self):
        events.append(('bool', self.name))
        return self.value
yes = Truth('yes', True)
no = Truth('no', False)

async def branches():
    a = mark('a', no) and await Pause('skip a', 1)
    b = mark('b', yes) or await Pause('skip b', 2)
    c = mark('c', yes) and await Pause('c await', no) and mark('skip c', 3)
    d = mark('d', no) or await Pause('d await', yes) or mark('skip d', 4)
    e = await Pause('then', 5) if mark('test', yes) else await Pause('skip else', 6)
    f = await Pause('skip then', 7) if await Pause('condition', no) else mark('else', 8)
    return a is no, b is yes, c is no, d is yes, e, f
run(branches())

original = ValueError('argument')
def fail():
    events.append('argument fails')
    raise original

async def failing_argument():
    try:
        collect(mark('before failure', 1), await Pause('before failure', 2), fail(), await Pause('must skip', 3))
    except ValueError as error:
        return error is original
    finally:
        events.append('failure finally')
run(failing_argument())

async def injected():
    try:
        return collect(mark('before throw', 1), await Pause('throw here', 2))
    except ValueError as error:
        await Pause('handler', None)
        return error is original
    finally:
        events.append('throw finally')
c = injected()
print(c.send(None), c.throw(original), events)
try:
    c.send('sent')
except StopIteration as error:
    print(error.value, events, c.cr_frame is None, c.cr_await is None)
events.clear()
c = injected()
print(c.send(None), c.close(), events, c.cr_frame is None, c.cr_await is None)
events.clear()

async def conditions():
    counter = 0
    while await Pause(('while', counter), counter < 3):
        counter += 1
        if await Pause(('continue', counter), counter == 1):
            continue
        if await Pause(('break', counter), counter == 2):
            break
    else:
        events.append('must skip loop else')
    return counter
run(conditions())

async def assertions():
    assert (await Pause('passed test', {'type': 'ready'}))['type'] == 'ready', await Pause('skipped', None)
    try:
        assert await Pause('failed test', False), await Pause('failure message', 'why')
    except AssertionError as error:
        events.append(str(error))
    try:
        assert 0, await Pause('message only', 17)
    except AssertionError as error:
        return error.args
run(assertions())

class Comparison:
    def __init__(self, label, result):
        self.label = label
        self.result = result
    def __lt__(self, other):
        events.append(('compare', self.label, other.label))
        return self.result

async def comparisons():
    start = Comparison('start', yes)
    middle = Comparison('middle', no)
    end = Comparison('end', yes)
    value = mark('left', start) < await Pause('middle value', middle) < await Pause('right value', end)
    if no_start < await Pause('condition middle', middle) < await Pause('skipped comparison', end):
        raise AssertionError('falsy first comparison should stop the chain')
    skipped = no_start < await Pause('value middle', middle) < await Pause('skipped value', end)
    return value is no, skipped is no
no_start = Comparison('no start', no)
run(comparisons())

async def yield_await():
    try:
        while True:
            try:
                received = yield await Pause('yield operand', 41)
                events.append(('asend', received))
            except ValueError as error:
                events.append(('injected', error is original))
                break
    finally:
        events.append('async generator finally')
g = yield_await()
step = g.__anext__()
print(step.send(None), events)
try:
    step.send(None)
except StopIteration as done:
    print(done.value, events)
step = g.asend(7)
print(step.send(None), events)
try:
    step.send(None)
except StopIteration as done:
    print(done.value, events)
try:
    g.athrow(original).send(None)
except StopAsyncIteration:
    print('closed', events, g.ag_frame is None)
events.clear()

def generator_operands():
    return 10 + (yield mark('yield argument', 1))
g = generator_operands()
print(next(g), events)
try:
    g.send(4)
except StopIteration as done:
    print(done.value, g.gi_frame is None)
