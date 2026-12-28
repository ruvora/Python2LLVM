import sys

original = ValueError('body')
replacement = IndexError('exit')

class Manager:
    def __enter__(self):
        return self
    def __exit__(self, kind, value, traceback):
        print('exit original', kind is ValueError, value is original, traceback is not None)
        print('exit active', sys.exception() is original)
        raise replacement

def body_error():
    with Manager():
        yield 'body'
        raise original

generator = body_error()
print(next(generator))
caller = KeyError('caller')
try:
    raise caller
except KeyError:
    try:
        next(generator)
    except IndexError as error:
        print('exit replacement', error is replacement, error.__context__ is original)
    print('caller restored', sys.exception() is caller)

class Suppress:
    def __enter__(self):
        return 1
    def __exit__(self, kind, value, traceback):
        print('suppressed', kind is IndexError, value is replacement, traceback is not None)
        return True

def thrown_error():
    with Suppress():
        yield 'before throw'
    yield 'after suppression'

generator = thrown_error()
print(next(generator))
print(generator.throw(replacement))
print('close', generator.close())

class FailedEnter:
    def __enter__(self):
        raise ValueError('enter')
    def __exit__(self, kind, value, traceback):
        print('must not call failed enter exit')

def failed_enter():
    with FailedEnter():
        yield 'must not run'

generator = failed_enter()
try:
    next(generator)
except ValueError as error:
    print('failed enter', error)
