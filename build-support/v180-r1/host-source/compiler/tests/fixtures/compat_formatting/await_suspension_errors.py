import sys
original = ValueError('original')
class Recover:
    def __await__(self):
        return self
    def __next__(self):
        return 'ready'
    def throw(self, error):
        print('throw', error is original, sys.exception() is None)
        raise StopIteration('recovered')

async def recover():
    value = await Recover()
    return value

c = recover()
print(c.send(None))
try:
    c.throw(original)
except StopIteration as error:
    print(error.value, c.cr_frame is None)

class NoThrow:
    def __await__(self):
        return self
    def __next__(self):
        return 'no throw'

async def no_throw():
    return await NoThrow()

c = no_throw()
print(c.send(None))
try:
    c.throw(original)
except ValueError as error:
    print(error is original, c.cr_frame is None)

class CloseCompletes:
    def __await__(self):
        return self
    def __next__(self):
        return 'close ready'
    def close(self):
        print('delegate close')
        raise StopIteration(7)

async def closing():
    value = await CloseCompletes()
    print('after close', value)
    return 8

c = closing()
print(c.send(None))
print(c.close(), c.cr_frame is None)

class Once:
    def __await__(self):
        yield 'once'
        return None

async def explicit_stop():
    await Once()
    raise StopIteration('explicit stop')

c = explicit_stop()
print(c.send(None))
try:
    c.send(None)
except RuntimeError as error:
    print(error, type(error.__cause__).__name__, error.__cause__.args)
try:
    c.send(None)
except RuntimeError as error:
    print(error)
