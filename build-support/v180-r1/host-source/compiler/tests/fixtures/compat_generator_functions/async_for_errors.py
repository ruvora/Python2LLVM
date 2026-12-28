events = []

def run(coroutine):
    try:
        print('pending', coroutine.send(None))
    except StopIteration as result:
        print('return', result.value)
    except Exception as error:
        print(type(error).__name__, str(error))
        if error.__cause__ is not None:
            print('cause', type(error.__cause__).__name__, error.__cause__.args)

class SyncStop:
    def __aiter__(self):
        return self
    def __anext__(self):
        raise StopAsyncIteration

async def stopped():
    async for item in SyncStop():
        print('unreachable')
    else:
        return 'else'

run(stopped())

class BadAwait:
    def __await__(self):
        events.append('acquire')
        raise ValueError('acquisition')

class Invalid:
    def __init__(self, value):
        self.value = value
    def __aiter__(self):
        return self
    def __anext__(self):
        events.append('anext')
        return self.value

async def invalid(value):
    async for item in Invalid(value):
        pass

run(invalid(3))
run(invalid(BadAwait()))
print(events)

class StopDuringAcquire:
    def __await__(self):
        raise StopAsyncIteration('acquisition')

run(invalid(StopDuringAcquire()))

class Driver:
    def __init__(self):
        self.first = True
    def __next__(self):
        if self.first:
            self.first = False
            return 'drive pause'
        raise ValueError('drive failed')
    def send(self, value):
        raise ValueError('drive failed')

class AwaitDriver:
    def __await__(self):
        events.append('driver acquire')
        return Driver()

c = invalid(AwaitDriver())
print(c.send(None), type(c.cr_await).__name__)
run(c)
print(c.cr_frame, c.cr_await, events)

async def handled():
    try:
        async for item in Invalid(AwaitDriver()):
            pass
    except ValueError as error:
        print('handled', error.args, running.cr_await)
        return 'caught'

running = handled()
print(running.send(None))
run(running)

async def records():
    yield [1]

async def bad_target():
    async for left, right in records():
        pass

run(bad_target())
