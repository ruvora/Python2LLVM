a, (b, c) = [1, [2, 3]]
print(a, b, c)
[] = []
[letter, emoji] = '한🙂'
print(letter, emoji)

def local_unpack(value):
    left, right = value
    for key, item in [('a', left), ('b', right)]:
        print(key, item)
    return left + right

print(local_unpack([7, 9]))

class Source:
    def __init__(self, count):
        self.count = count
        self.index = 0
    def __iter__(self):
        print('iter')
        return self
    def __next__(self):
        print('next', self.index)
        if self.index == self.count:
            raise StopIteration
        value = self.index
        self.index = self.index + 1
        return value

first, second = Source(2)
print(first, second)
try:
    first, second = Source(1)
except ValueError as error:
    print(error)
try:
    first, second = Source(3)
except ValueError as error:
    print(error)
first = 'old'
try:
    first, (second, third) = [1, [2]]
except ValueError as error:
    print(first, error)

class Destination:
    def __set__(self, instance, value):
        print('store', value)

class Target:
    one = Destination()
    two = Destination()

target = Target()
target.one, target.two = [4, 5]
