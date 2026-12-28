class Number(int):
    pass
class Named(int):
    def __new__(cls, value, name):
        self = super().__new__(cls, value)
        self.name = name
        return self
    def __repr__(self):
        return self.name
class Converted(int):
    def __int__(self):
        print('convert int')
        return 41

value = Number(7)
value.label = 'live'
print(type(value).__name__, isinstance(value, int), int(value), repr(value), str(value), value.__dict__)
print(type(value + 1).__name__, value + 1, value * 3, value & 3, value == 7)
values = {value: 'first'}
values[7] = 'updated'
print(len(values), next(iter(values)) is value, values[Number(7)])
named = Named(16, 'LITERAL')
print(repr(named), str(named), int(named), named + 1, named == 16, named.name)
print(int.__new__(Number, Converted(5)))
print(int.__int__(Converted(5)), int.__index__(Converted(5)))
print(value.__dict__ is value.__dict__)
value.__dict__['other'] = 9
print(value.other, value.real, value.numerator, value.denominator)
print(Number(2**100) + 1)
class Empty(int):
    __slots__ = ()
try:
    Empty(3).label = 'forbidden'
except AttributeError as error:
    print(type(error).__name__, str(error))
try:
    class Invalid(int):
        __slots__ = ('field',)
except TypeError as error:
    print(type(error).__name__, str(error))

