print(-17 // 7, -17 % 7, 17 // -7, 17 % -7)
print((1 << 2000) / (1 << 2000))
print(2 ** 100, 3 ** -3, 17 >> 100, -17 >> 100)
print(17 & 7, 17 | 7, 17 ^ 7, ~17, +True)
print(True & False, True | False, True ^ True)
print('한🙂' * 2, 2 * b'\x00\xff', [1, 2] * 2, (1,) * 3)
print(-5.25 // 3.0, -5.25 % 3.0, -0.0 / 3.0)

class Left:
    def __floordiv__(self, other):
        print('left-floor')
        return NotImplemented
    def __rfloordiv__(self, other):
        print('left-reflected')
        return 'left'

class Right(Left):
    def __rfloordiv__(self, other):
        print('right-reflected')
        return 'right'

print(Left() // Right())
try:
    print(7 // 0)
except ZeroDivisionError as error:
    print(error)
try:
    print(7 % 0)
except ZeroDivisionError as error:
    print(error)
try:
    print(1 << -1)
except ValueError as error:
    print(error)
