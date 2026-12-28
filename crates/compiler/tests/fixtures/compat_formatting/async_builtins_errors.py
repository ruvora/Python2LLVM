for receiver in (1, None, []):
    try:
        aiter(receiver)
    except TypeError as error:
        print(error)
    try:
        anext(receiver)
    except TypeError as error:
        print(error)

class BadAiter:
    def __aiter__(self):
        return 1

try:
    aiter(BadAiter())
except TypeError as error:
    print(error)

class Raw:
    def __anext__(self):
        return 3

print('raw', anext(Raw()))
wrapper = anext(Raw(), None)
try:
    next(wrapper)
except TypeError as error:
    print(error)

class SyncStop:
    def __anext__(self):
        raise StopAsyncIteration('synchronous')

try:
    anext(SyncStop(), 'default')
except StopAsyncIteration as error:
    print('sync stop', error)

class AcquireStop:
    def __await__(self):
        raise StopAsyncIteration('acquisition')

class AcquireSource:
    def __anext__(self):
        return AcquireStop()

wrapper = anext(AcquireSource(), 'default')
try:
    next(wrapper)
except StopAsyncIteration as error:
    print('acquire stop', error)

class DriveStop:
    def __next__(self):
        raise StopAsyncIteration('drive')
    def send(self, value):
        raise StopAsyncIteration('drive')
    def throw(self, *args):
        raise StopAsyncIteration('drive')
    def close(self):
        raise StopAsyncIteration('drive')

class DriveAwaitable:
    def __await__(self):
        return DriveStop()

class DriveSource:
    def __anext__(self):
        return DriveAwaitable()

sentinel = []
wrapper = anext(DriveSource(), sentinel)
for operation in ('next', 'send', 'throw', 'close'):
    try:
        if operation == 'next':
            next(wrapper)
        elif operation == 'send':
            wrapper.send(None)
        elif operation == 'throw':
            wrapper.throw()
        else:
            wrapper.close()
    except StopIteration as stopped:
        print(operation, 'default', stopped.value is sentinel)

for call in (
    lambda: aiter(), lambda: aiter(None, None), lambda: aiter(x=None),
    lambda: anext(), lambda: anext(None, None, None), lambda: anext(x=None),
):
    try:
        call()
    except TypeError as error:
        print(error)
