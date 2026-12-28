import sys

async def leaf(value):
    print('leaf', value)
    return value + 1

async def outer():
    print('outer', running.cr_running, running.cr_await is None)
    first = await leaf(2)
    print('first', first)
    values = [await leaf(item) for item in [4, 5]]
    print(values)
    def default(value=await leaf(7)):
        return value
    print(default(), (lambda value=await leaf(8): value)())
    return await leaf(first)

running = outer()
try:
    running.send(None)
except StopIteration as error:
    print('result', error.value)
print(running.cr_frame is None)

held = object()
class ImmediateIterator:
    def __iter__(self):
        raise AssertionError('await must not call iter')
    def __next__(self):
        print('await next')
        raise StopIteration(held)

class Immediate:
    def __await__(self):
        print('await protocol')
        return ImmediateIterator()

async def custom():
    return await Immediate()

running = custom()
try:
    running.send(None)
except StopIteration as error:
    print('identity', error.value is held)

async def failure():
    raise ValueError('nested failure')

async def caught():
    try:
        await failure()
    except ValueError as error:
        print(error, error.__traceback__.tb_frame.f_code.co_name)
        return 'recovered'
    finally:
        print('await cleanup')

running = caught()
try:
    running.send(None)
except StopIteration as error:
    print(error.value)

async def iterable():
    return [1, 2]

async def generator_source():
    result = (item for item in await iterable())
    return list(result)

running = generator_source()
try:
    running.send(None)
except StopIteration as error:
    print(error.value)
