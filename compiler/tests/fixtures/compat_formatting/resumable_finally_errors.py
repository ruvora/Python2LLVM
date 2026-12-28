import sys

original = ValueError('body')

def pending_error():
    try:
        raise original
    finally:
        print('active before', sys.exception() is original)
        yield 'cleanup'
        print('active after', sys.exception() is original)

generator = pending_error()
print(next(generator))
caller = KeyError('caller')
try:
    raise caller
except KeyError:
    try:
        next(generator)
    except ValueError as error:
        print('original', error is original, error.__context__ is None)
    print('caller restored', sys.exception() is caller)

original = ValueError('old body')
replacement = IndexError('replacement')
generator = pending_error()
print(next(generator))
try:
    raise caller
except KeyError:
    try:
        generator.throw(replacement)
    except IndexError as error:
        print('replacement', error is replacement, error.__context__ is original)
    print('caller restored', sys.exception() is caller)

def bare_reraise():
    try:
        raise original
    finally:
        yield 'before bare raise'
        raise

original = ValueError('bare')
generator = bare_reraise()
print(next(generator))
try:
    raise caller
except KeyError:
    try:
        next(generator)
    except ValueError as error:
        print('bare original', error is original, error.__context__ is None)

def ignored_close():
    try:
        yield 'body'
    finally:
        yield 'cleanup'

generator = ignored_close()
print(next(generator))
frame = generator.gi_frame
try:
    generator.close()
except RuntimeError as error:
    print(error)
print('still suspended', generator.gi_suspended, generator.gi_frame is frame)
print('second close', generator.close(), generator.gi_frame is None)

def cleanup_return():
    try:
        yield 'body'
    finally:
        return 'close result'

generator = cleanup_return()
print(next(generator))
print('close value', generator.close())

def suppress_error():
    try:
        raise ValueError('discarded')
    finally:
        yield 'cleanup before override'
        return 42

generator = suppress_error()
print(next(generator))
try:
    next(generator)
except StopIteration as stopped:
    print('suppressed return', stopped.value)
