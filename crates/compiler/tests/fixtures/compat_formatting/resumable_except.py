import sys
original = ValueError('body')
readers = []
def handling():
    try:
        yield 'body'
    except (ValueError, IndexError) as caught:
        print('caught', caught is original, sys.exception() is original)
        def read():
            return caught
        readers.append(read)
        yield 'handler'
        print('resumed active', sys.exception() is original)
    else:
        yield 'else'
    finally:
        yield 'finally'
    yield 'after'

g = handling()
frame = g.gi_frame
print(next(g), g.throw(original), 'caught' in frame.f_locals)
caller = KeyError('caller')
try:
    raise caller
except KeyError:
    print(next(g), sys.exception() is caller)
print('alias gone', 'caught' not in frame.f_locals)
try:
    readers[0]()
except NameError as error:
    print(error.name)
print(next(g), next(g, 'done'), original.__context__ is None)
print(list(handling()))

def nested():
    try:
        yield 'outer ready'
    except ValueError as outer:
        try:
            yield 'inner ready'
        except IndexError as inner:
            yield ('inner', sys.exception() is inner)
        yield ('outer restored', sys.exception() is outer)

g = nested()
print(next(g), g.throw(original), g.throw(IndexError('inner')))
print(next(g), next(g, 'done'))

def loops():
    for item in [1, 2, 3]:
        try:
            yield item
            raise ValueError(item)
        except ValueError as caught:
            yield caught.args
            if item == 1:
                continue
            break
    else:
        yield 'must not run'
    yield 'after loop'

print(list(loops()))
