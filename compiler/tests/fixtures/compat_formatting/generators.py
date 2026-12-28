def outer():
    print('outer')
    return [1, 2, 3, 4]

def keep(value):
    print('filter', value)
    return value % 2 == 0

def item(value):
    print('item', value)
    return str(value * 10)

generator = (item(value) for value in outer() if keep(value))
print('created', type(generator).__name__, iter(generator) is generator)
print(next(generator))
print('between')
print(generator.send('ignored'))
print(next(generator, 'end'))
print(next(generator, 'again'))
print('|'.join(str(value) for value in [7, 8, 9]))
print(''.join(str(value) for value in []))

class Broken:
    def __iter__(self):
        print('eager iter')
        raise ValueError('creation failed')

try:
    unused = (value for value in Broken())
except ValueError as error:
    print(error)
