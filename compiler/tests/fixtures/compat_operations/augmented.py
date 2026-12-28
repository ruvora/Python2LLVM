values = [1]
alias = values
values += (2, 3)
print(values, alias is values)
values *= 2
print(values, alias is values)
values += values
print(values, alias is values)
number = 17
number //= 3
number <<= 2
number |= 3
number **= 2
print(number)

class Number:
    def __iadd__(self, other):
        print('iadd', other)
        return NotImplemented
    def __add__(self, other):
        print('add', other)
        return 7

class Field:
    def __get__(self, instance, owner):
        print('getter')
        return Number()
    def __set__(self, instance, value):
        print('setter', value)

class Box:
    value = Field()

def receiver():
    print('receiver')
    return Box()

def rhs():
    print('rhs')
    return 3

receiver().value += rhs()

items = [[1]]
shared = items[0]
def index():
    print('index')
    return 0

items[index()] *= rhs()
print(items, items[0] is shared)

class FailingSource:
    def __init__(self):
        self.first = True
    def __iter__(self):
        print('iter')
        return self
    def __next__(self):
        if self.first:
            self.first = False
            return 'yielded'
        raise ValueError('partial')

values = []
try:
    values += FailingSource()
except ValueError as error:
    print(error, values)
