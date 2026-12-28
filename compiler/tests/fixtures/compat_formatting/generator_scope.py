value = 'global'
g = (value + '!' for value in ['a', 'b'])
print(value, next(g), value, next(g), value)

def make():
    offset = 10
    result = (offset + item for item in [1, 2])
    offset = 20
    return result

print(list(make()))

def closures():
    result = (lambda: item for item in [1, 2, 3])
    first = next(result)
    print(first())
    second = next(result)
    print(first(), second())
    next(result)
    print(first(), second())
    result.close()
    print(first(), second())

closures()

def nested():
    prefix = 'p'
    result = ((prefix + str(inner) for inner in [outer]) for outer in [1, 2])
    prefix = 'q'
    return result

g = nested()
print(list(next(g)), list(next(g)))
print(next(g, None))

class Owner:
    value = 'class'
    result = (value for item in [1])

print(next(Owner.result))
