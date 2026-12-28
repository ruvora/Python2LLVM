import sys
events = []
body_error = ValueError('body')

class Pause:
    def __init__(self, label):
        self.label = label
    def __await__(self):
        events.append(('wait', self.label))
        try:
            value = yield self.label
            return value
        finally:
            events.append(('wait done', self.label))

class Manager:
    def __init__(self, name, suppress=False, enter_fail=False, exit_fail=False):
        self.name = name
        self.suppress = suppress
        self.enter_fail = enter_fail
        self.exit_fail = exit_fail
    async def __aenter__(self):
        events.append(('enter', self.name))
        value = await Pause('enter ' + self.name)
        if self.enter_fail:
            raise ValueError('enter failed')
        return value
    async def __aexit__(self, kind, value, traceback):
        events.append(('exit', self.name, kind.__name__ if kind is not None else None,
                       sys.exception() is value, traceback is not None))
        value = await Pause('exit ' + self.name)
        events.append(('exit resumed', self.name, sys.exception() is body_error))
        if self.exit_fail:
            raise TypeError('exit failed')
        return self.suppress

async def failing(manager):
    async with manager:
        raise body_error
    return 'suppressed'

c = failing(Manager('suppress', True))
print(c.send(None))
try:
    raise KeyError('caller one')
except KeyError as caller:
    print(c.send(None), sys.exception() is caller)
try:
    raise IndexError('caller two')
except IndexError as caller:
    try:
        c.send(None)
    except StopIteration as result:
        print(result.value)
    print('caller restored', sys.exception() is caller)
print(sys.exception(), c.cr_await, c.cr_frame, events)

events.clear()
body_error = ValueError('propagated')
c = failing(Manager('propagate'))
print(c.send(None), c.send(None))
try:
    c.send(None)
except ValueError as error:
    print(error is body_error, c.cr_await, c.cr_frame)
print(sys.exception(), events)

events.clear()
body_error = ValueError('caller preserved')
c = failing(Manager('caller preserved'))
print(c.send(None))
original_caller = None
try:
    raise KeyError('original caller')
except KeyError as caller:
    original_caller = caller
    print(c.send(None), sys.exception() is caller)
try:
    raise IndexError('replacement caller')
except IndexError as caller:
    try:
        c.send(None)
    except ValueError as error:
        print(error is body_error, error.__context__ is original_caller)
    print('nonsuppress caller restored', sys.exception() is caller)
print(sys.exception(), c.cr_await, c.cr_frame, events)

events.clear()
body_error = ValueError('original')
c = failing(Manager('raise exit', False, False, True))
print(c.send(None), c.send(None))
try:
    c.send(None)
except TypeError as error:
    print(error.args, error.__context__ is body_error)
print(sys.exception(), c.cr_frame, events)

async def partial():
    async with Manager('outer', True), Manager('failed', False, True):
        events.append('unreachable')
    return 'partial restored'

events.clear()
c = partial()
print(c.send(None), c.send(None), c.send(None))
try:
    c.send(None)
except StopIteration as result:
    print(result.value, events)

async def returning(manager):
    async with manager:
        return 'return value'

events.clear()
c = returning(Manager('cancel enter'))
print(c.send(None), c.close(), c.cr_frame, events)
events.clear()
c = returning(Manager('cancel exit'))
print(c.send(None), c.send(None), c.close(), c.cr_frame, events)

def run(coroutine):
    try:
        coroutine.send(None)
    except Exception as error:
        print(type(error).__name__, str(error), error.__cause__)

class InvalidEnter:
    def __aenter__(self):
        return 3
    async def __aexit__(self, kind, value, traceback):
        events.append('unreachable exit')

class InvalidExit:
    async def __aenter__(self):
        return None
    def __aexit__(self, kind, value, traceback):
        return 3

class NoneExit:
    async def __aenter__(self):
        events.append('none enter')
    __aexit__ = None

async def use(manager):
    async with manager:
        events.append('body')

events.clear()
run(use(InvalidEnter()))
run(use(InvalidExit()))
run(use(NoneExit()))
print(events)
