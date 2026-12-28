async def simple():
    try:
        print('entered')
        return 'result'
    finally:
        print('cleanup')

coroutine = simple()
try:
    iter(coroutine)
except TypeError as error:
    print(error)
try:
    next(coroutine)
except TypeError as error:
    print(error)
coroutine.close()
print('closed without entering')

coroutine = simple()
try:
    coroutine.send(None)
except StopIteration as error:
    print(error.value)

original = StopIteration('payload')
async def stopped():
    raise original

coroutine = stopped()
try:
    coroutine.send(None)
except RuntimeError as error:
    print(error, error.__cause__ is original, error.__context__ is original, error.__suppress_context__)
print(coroutine.cr_frame is None)

injected = ValueError('injected')
coroutine = simple()
try:
    coroutine.throw(injected)
except ValueError as error:
    print(error is injected, error)
print(coroutine.cr_frame is None)

async def failure():
    raise ValueError('body failure')

coroutine = failure()
try:
    coroutine.send(None)
except ValueError as error:
    print(error, error.__traceback__.tb_next.tb_frame.f_code.co_name)
print(coroutine.cr_frame is None)
