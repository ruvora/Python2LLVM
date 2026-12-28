for value in [1, True, 1.5, b'abc', None, NotImplemented, 'text']:
    print(type(value).__name__, hasattr(value, '__get__'),
          hasattr(value, '__set__'), hasattr(value, '__delete__'),
          getattr(value, '__get__', 'missing'))

try:
    getattr(1, '__get__')
except AttributeError as error:
    print(str(error))


class Described:
    def __get__(self, instance, owner):
        return 'real descriptor'


class Owner:
    field = Described()


print(hasattr(Described(), '__get__'), Owner().field)
