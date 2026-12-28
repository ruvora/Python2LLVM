import sys

def decorated(function):
    print('decorated', function.__name__, bool(function.__code__.co_flags & 128))
    return function

@decorated
async def result(value: int = 3) -> int:
    print('body', value, running.cr_running, running.cr_frame is sys._getframe())
    return value + 1

running = result(7)
print('created', type(running).__name__, running.cr_running, running.cr_suspended, running.cr_await)
print(result.__code__ is running.cr_code, running.cr_frame.f_code is running.cr_code)
print(running.cr_frame.f_locals['value'], result.__annotations__['return'] is int)
try:
    running.send(1)
except TypeError as error:
    print(error)
try:
    running.send(None)
except StopIteration as error:
    print('returned', error.value, error.args)
print(running.cr_frame is None, running.cr_running, running.cr_suspended)
try:
    running.send(None)
except RuntimeError as error:
    print(error)
print(running.close(), running.close())

def make():
    value = 10
    async def captured(extra):
        return value + extra
    coroutine = captured(2)
    value = 20
    return coroutine

coroutine = make()
print(coroutine.__name__, coroutine.__qualname__, coroutine.cr_code.co_freevars)
wrapper = coroutine.__await__()
print(type(wrapper).__name__, iter(wrapper) is wrapper)
try:
    next(wrapper)
except StopIteration as error:
    print(error.value)
print(coroutine.cr_frame is None)

async def empty():
    print('empty body')

closed = empty()
print(closed.close(), closed.cr_frame is None)
empty_coroutine = empty()
try:
    empty_coroutine.send(None)
except StopIteration as error:
    print(error.args, error.value)

class Owner:
    async def method(self, value):
        return value * 2
    @staticmethod
    async def static(value):
        return value * 3

method = Owner().method(4)
static = Owner.static(5)
try:
    method.send(None)
except StopIteration as error:
    print(error.value)
try:
    static.__await__().send(None)
except StopIteration as error:
    print(error.value)
