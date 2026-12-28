class Piece:
    def __str__(self):
        print('str')
        return 'str-value'
    def __repr__(self):
        print('repr')
        return 'repr-value'
    def __format__(self, spec):
        print('format', spec)
        return 'custom:' + spec

def make():
    print('value')
    return Piece()

def spec():
    print('spec')
    return '>12'

print(f'a{make()!r:{spec()}}b')
print(f'a{make()!s:{spec()}}b')
print(f'a{make():{spec()}}b')
print(f'{make()!a}')

class Leaf:
    def __repr__(self):
        values[1] = 'updated'
        return 'leaf'

values = [Leaf(), 'old']
print(repr(values))
print(str(values[0]))
