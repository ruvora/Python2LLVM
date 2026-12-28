class Items:
    def __init__(self):
        self.values = iter([1, 2, 3])
    def __aiter__(self):
        print('aiter')
        return self
    async def __anext__(self):
        print('anext')
        try:
            return next(self.values)
        except StopIteration:
            raise StopAsyncIteration

class Manager:
    def __init__(self, name, suppress=False):
        self.name = name
        self.suppress = suppress
    async def __aenter__(self):
        print('aenter', self.name)
        return self.name
    async def __aexit__(self, kind, value, traceback):
        print('aexit', self.name, kind.__name__ if kind is not None else None)
        return self.suppress

async def main():
    result = []
    async for item in Items():
        if item == 2:
            continue
        result.append(item)
    else:
        print('loop else', result)
    async for item in Items():
        print('break', item)
        break
    else:
        print('must not execute')
    async with Manager('outer') as outer, Manager('inner') as inner:
        print('body', outer, inner)
    async with Manager('suppressed', True):
        raise ValueError('suppressed')
    print('after suppression')
    try:
        async with Manager('propagated'):
            raise ValueError('visible')
    except ValueError as error:
        print(error)
    async for item in Items():
        async with Manager('loop scope'):
            if item == 1:
                continue
            break
    async with Manager('return scope'):
        return 9

running = main()
try:
    running.send(None)
except StopIteration as error:
    print('returned', error.value)

class SyncStop:
    def __aiter__(self):
        return self
    def __anext__(self):
        raise StopAsyncIteration

async def stopped():
    async for item in SyncStop():
        print('must not execute')
    else:
        print('synchronous StopAsyncIteration ends loop')

running = stopped()
try:
    running.send(None)
except StopIteration:
    print('finished')
