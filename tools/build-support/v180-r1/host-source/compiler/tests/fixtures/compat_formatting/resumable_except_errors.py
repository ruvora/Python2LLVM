import sys
original = ValueError('original')
def selector():
    print('selector active', sys.exception() is original)
    return ValueError
def selection():
    try:
        yield 'ready'
    except selector() as error:
        yield error is original
g = selection()
print(next(g), g.throw(original), next(g, 'done'))

replacement = IndexError('selector failed')
def failed_selector():
    raise replacement
def invalid_selection():
    try:
        try:
            yield 'ready'
        except failed_selector():
            yield 'must not run'
        except:
            yield 'must not catch selector failure'
    except IndexError as error:
        yield (error is replacement, error.__context__ is original)
g = invalid_selection()
print(next(g), g.throw(original), next(g, 'done'))

def no_match():
    try:
        yield 'no match'
    except IndexError:
        yield 'must not run'
g = no_match()
print(next(g))
try:
    g.throw(original)
except ValueError as error:
    print('unmatched', error is original, g.gi_frame is None)

def reraising():
    try:
        yield 'before caught'
    except ValueError as caught:
        yield 'caught'
        raise
g = reraising()
print(next(g), g.throw(original))
caller = KeyError('caller')
try:
    raise caller
except KeyError:
    try:
        next(g)
    except ValueError as error:
        print('reraise', error is original, error.__context__ is None)
    print('caller restored', sys.exception() is caller)

def close_handler():
    try:
        yield 'body'
    except:
        yield 'ignored close'
g = close_handler()
print(next(g))
try:
    g.close()
except RuntimeError as error:
    print(error, g.gi_frame is not None)
print(g.close(), g.gi_frame is None)
