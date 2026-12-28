import math
for value in (0, True, 15, 25, -15, -25, 2**100, 0.0, -0.0, 0.5, 1.5, 2.5, 2.675, 1.005):
    print(round(value), round(value, None), round(value, 0), round(value, 2), round(value, -1))
class R:
    def __round__(self, *args):
        return list(args)
print(round(R()), round(R(), None), round(R(), 'unconverted'))
class I(int):
    def __round__(self, *args):
        return ('subtype', args)
print(round(I(3)), round(I(3), 2))
class Index:
    def __index__(self):
        print('digits.index')
        return 2
print(round(1.005, Index()))
print(round(number=15, ndigits=-1))
for fn in (lambda: round(), lambda: round(1, 2, 3), lambda: round(1, foo=2),
           lambda: round(1, 2, ndigits=3), lambda: round(1, number=2), lambda: round(None),
           lambda: round(math.nan), lambda: round(math.inf), lambda: round(1, 1.5),
           lambda: round(1.7976931348623157e308, -308)):
    try:
        print(fn())
    except Exception as e:
        print(type(e).__name__, str(e))
print(round(math.inf, 2), round(math.nan, 2), round(-0.5, 0))
