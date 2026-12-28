original = ValueError('original')
class Delegate:
    def __iter__(self):
        print('iter')
        return self
    def __next__(self):
        return 'ready'
    def throw(self, error):
        print('throw', error is original)
        raise StopIteration('recovered')
    def close(self):
        print('close')
        raise StopIteration('close value')

def outer():
    result = yield from Delegate()
    print('continued', result)
    return 'done'

g = outer()
print(next(g), type(g.gi_yieldfrom).__name__)
try:
    g.throw(original)
except StopIteration as error:
    print(error.value, g.gi_frame is None)
g = outer()
print(next(g))
print(g.close(), g.gi_frame is None)

class NoThrow:
    def __iter__(self):
        return self
    def __next__(self):
        return 1

def no_throw():
    return (yield from NoThrow())
g = no_throw()
print(next(g))
try:
    g.throw(original)
except ValueError as error:
    print(error is original, g.gi_frame is None)

async def coroutine():
    return 1
target = coroutine()
def invalid():
    yield from target
g = invalid()
try:
    next(g)
except TypeError as error:
    print(error)
target.close()
