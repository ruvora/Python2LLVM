import math

print(sum([]), sum([], start=True), sum([], -0.0))
print(sum([True, False, 2**100, -2**80], 17))
print(sum(1 for i in range(10) if i % 2 == 0))
byte = next(iter(b'a'))
print(byte is int('97'), int('-5') is int('-5'), int('256') is int('256'), int('999') is int('1000'))
print(sum([1e100, 1.0, -1e100]), sum([1e100, 1.0, -1e100], True))
print(sum([1.0, 2**1000, -2**1000, 2.0], 0.0))
print(sum([math.inf, -math.inf]), sum([1.0, math.inf, 2.0]))
print(sum([[1, 2], [3]], []))

class Accumulator:
    def __add__(self, other):
        print('add', other)
        return 10

print(sum([2, 3], start=Accumulator()))

class BadIterable:
    def __iter__(self):
        print('iter')
        raise ValueError('iteration failed first')

for action in (
    lambda: sum(),
    lambda: sum(iterable=[]),
    lambda: sum([], 0, start=0),
    lambda: sum([], bad=0),
    lambda: sum(BadIterable(), 'string'),
    lambda: sum([], ''),
    lambda: sum([], b''),
    lambda: sum([], bytearray()),
    lambda: sum([10**1000], start=1.0),
):
    try:
        action()
    except Exception as error:
        print(type(error).__name__, str(error))
