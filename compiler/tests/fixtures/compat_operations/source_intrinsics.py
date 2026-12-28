import builtins


def exercise():
    print(len([1, 2]), len((1,)), len('a한🙂'), len(b'abc'))
    print(abs(-9223372036854775808), abs(-0.0), abs(True))
    print(list(range(3, -5, -2)))
    for value in range(9223372036854775806, 9223372036854775807, 2):
        print(value)
    for value in range(10**30, 10**30 + 2):
        print(value)
    try:
        range(1, 2, 0)
    except ValueError as error:
        print(str(error))

    class Index:
        def __index__(self):
            print('index')
            return 2

    class Special(list):
        def __len__(self):
            return 41

        def __abs__(self):
            return 'custom abs'

        def __iter__(self):
            return iter((88, 99))

    print(list(range(Index())))
    special = Special()
    print(len(special), abs(special))
    for value in special:
        print(value)

    items = [1, 2]
    visited = []
    for item in items:
        visited.append(item)
        if item == 1:
            items.append(3)
            items.pop(0)
    else:
        visited.append('done')
    for item in (4, 5):
        visited.append(item)
        break
    else:
        visited.append('wrong')
    print(visited)


def local(len, abs, range):
    print(len([1]), abs(-2), range(3))


def canonical():
    return len((1, 2, 3))


def rebound_during_argument():
    def change():
        globals()['len'] = lambda value: 'second'
        return [1, 2]

    print(len(change()))
    print(len([]))
    del globals()['len']


exercise()
local(lambda value: 'local len', lambda value: 'local abs', lambda value: 'local range')
saved_len = builtins.len
try:
    builtins.len = lambda value: 'rebound builtin'
    print(canonical())
finally:
    builtins.len = saved_len
print(canonical())
rebound_during_argument()
