import sys

def shape(error):
    if isinstance(error, BaseExceptionGroup):
        return (type(error).__name__, error.message, [shape(child) for child in error.exceptions])
    return (type(error).__name__, str(error))

class Pause:
    def __init__(self, label):
        self.label = label
    def __await__(self):
        value = yield self.label
        return value

events = []
value = ValueError('value')
other = TypeError('other')
original = ExceptionGroup('body', [value, other])
saved = []

def selector(name, selected):
    active = original if not saved else saved[-1]
    events.append((name, sys.exception() is active))
    return selected

async def suspended():
    try:
        try:
            try:
                await Pause('body pause')
                raise original
            finally:
                events.append(('cleanup before', sys.exception() is original))
                await Pause('cleanup pause')
                events.append(('cleanup after', sys.exception() is original))
        except* selector('select value', ValueError) as caught:
            saved.append(caught)
            events.append(('handled value', caught.exceptions[0] is value, sys.exception() is caught))
        except* selector('select type', TypeError) as caught:
            saved.append(caught)
            events.append(('reraised type', caught.exceptions[0] is other, sys.exception() is caught))
            raise
    finally:
        events.append(('outer finally', isinstance(sys.exception(), ExceptionGroup)))

coroutine = suspended()
frame = coroutine.cr_frame
print('coroutine', coroutine.send(None), coroutine.cr_frame is frame)
first = KeyError('first caller')
try:
    raise first
except KeyError:
    print('pending', coroutine.send(None), sys.exception() is first, original.__context__ is first)
second = IndexError('second caller')
try:
    raise second
except IndexError:
    try:
        coroutine.send(None)
    except ExceptionGroup as caught:
        print('propagated', shape(caught), caught.exceptions[0] is other, caught.__context__ is first)
    print('caller restored', sys.exception() is second)
print('events', events)
print('finished', coroutine.cr_frame is None, 'caught' not in frame.f_locals, sys.exception() is None)

class RequestProcessed(Exception):
    pass

class Manager:
    async def __aenter__(self):
        await Pause('enter pause')
        return self
    async def __aexit__(self, cls, error, tb):
        events.append(('exit payload', cls is RequestProcessed, isinstance(error, RequestProcessed), tb is not None))
        await Pause('exit pause')
        events.append(('exit active', sys.exception() is error))
        return False

async def asgi_pattern():
    try:
        async with Manager():
            await Pause('response pause')
            raise RequestProcessed('complete')
    except* RequestProcessed as caught:
        events.append(('request handled', type(caught).__name__, caught.exceptions[0].args))
    return 'response complete'

events = []
coroutine = asgi_pattern()
print('asgi', coroutine.send(None), coroutine.send(None), coroutine.send(None))
try:
    coroutine.send(None)
except StopIteration as stopped:
    print('asgi result', stopped.value, events)

def generator(mode):
    try:
        try:
            received = yield 'generator pause'
            if mode:
                raise ExceptionGroup('generator', [ValueError(received), TypeError('rest')])
        finally:
            yield 'generator cleanup'
    except* ValueError as caught:
        print('generator handler', caught.exceptions[0].args, sys.exception() is caught)
    except* TypeError:
        raise
    else:
        yield 'generator else'
    finally:
        yield 'generator final'
    return 'generator return'

g = generator(True)
print('generator', next(g), g.send('received'), next(g))
try:
    next(g)
except ExceptionGroup as caught:
    print('generator error', shape(caught))
g = generator(False)
print('normal', next(g), g.send(None), next(g), next(g))
try:
    next(g)
except StopIteration as stopped:
    print('normal return', stopped.value)

def injected():
    try:
        yield 'inject ready'
    except* ValueError as caught:
        print('injected handler', caught.exceptions[0] is value, sys.exception() is caught)
    return 'injected done'

g = injected()
print(next(g))
try:
    g.throw(value)
except StopIteration as stopped:
    print(stopped.value)

async def merged_after_await():
    try:
        await Pause('merged pause')
        raise ExceptionGroup('merged', [ValueError('v'), TypeError('t')])
    except* ValueError:
        raise RuntimeError('new')

coroutine = merged_after_await()
print(coroutine.send(None))
try:
    coroutine.send(None)
except ExceptionGroup as error:
    names = []
    tb = error.__traceback__
    while tb is not None:
        names.append(tb.tb_frame.f_code.co_name)
        tb = tb.tb_next
    print('merged coroutine traceback', names)
