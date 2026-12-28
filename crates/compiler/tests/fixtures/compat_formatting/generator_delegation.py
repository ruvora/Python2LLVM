marker = ['same value']
def child():
    print('child begins')
    value = yield 'child pause'
    print('child resumed', value is marker)
    return value

def outer():
    value = yield from child()
    print('outer resumed', value is marker)
    yield value
    return 'done'

g = outer()
print(g.gi_yieldfrom)
print(next(g))
delegated = g.gi_yieldfrom
print(type(delegated).__name__, delegated.gi_suspended)
print(g.send(marker) is marker, g.gi_yieldfrom)
try:
    next(g)
except StopIteration as error:
    print(error.value, g.gi_frame is None, delegated.gi_frame is None)

def flat():
    for source in [[1, 2], (), '한🙂']:
        result = yield from source
        print('delegate return', result)

print(list(flat()))
g = (lambda: (yield from child()))()
print(next(g))
try:
    g.send(marker)
except StopIteration as error:
    print('lambda result', error.value is marker)
