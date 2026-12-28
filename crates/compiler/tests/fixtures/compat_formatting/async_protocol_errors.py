def run(coroutine):
    try:
        coroutine.send(None)
    except StopIteration:
        print('finished')
    except TypeError as error:
        print(error)
        if error.__cause__ is not None:
            print('cause', type(error.__cause__).__name__, error.__cause__.args)
    except ValueError as error:
        print('original', error)

class InvalidNext:
    def __aiter__(self):
        return self
    def __anext__(self):
        return 3

async def invalid_next():
    async for item in InvalidNext():
        pass

run(invalid_next())

class BadAwait:
    def __await__(self):
        raise ValueError('await acquisition')

class FailedNext:
    def __aiter__(self):
        return self
    def __anext__(self):
        return BadAwait()

async def failed_next():
    async for item in FailedNext():
        pass

run(failed_next())

class FailingIterator:
    def __next__(self):
        raise ValueError('await drive')

class DriveAwait:
    def __await__(self):
        return FailingIterator()

class DriveNext:
    def __aiter__(self):
        return self
    def __anext__(self):
        return DriveAwait()

async def drive_next():
    async for item in DriveNext():
        pass

run(drive_next())

class BadEnter:
    def __aenter__(self):
        return 3
    async def __aexit__(self, kind, value, traceback):
        print('must not exit failed enter')

async def bad_enter():
    async with BadEnter():
        pass

run(bad_enter())

class BadAwaitIterator:
    def __await__(self):
        return []

class BadEnterAwait:
    def __aenter__(self):
        return BadAwaitIterator()
    async def __aexit__(self, kind, value, traceback):
        print('must not exit invalid await')

async def bad_enter_await():
    async with BadEnterAwait():
        pass

run(bad_enter_await())

class BadExit:
    async def __aenter__(self):
        return 1
    def __aexit__(self, kind, value, traceback):
        return 3

async def bad_exit():
    async with BadExit():
        pass

run(bad_exit())
