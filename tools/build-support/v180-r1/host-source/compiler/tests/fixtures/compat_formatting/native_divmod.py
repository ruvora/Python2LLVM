import math

for a in (0, 1, -1, 7, -7, 2**160 + 17, -(2**160 + 17)):
    for b in (1, -1, 3, -3, 2**80):
        print(divmod(a, b))
for a, b in ((0.0, 3.0), (-0.0, 3.0), (0.0, -3.0), (7.0, 3.0), (-7.0, 3.0),
             (1.0, 0.1), (1, 2.0), (True, 2), (math.inf, 2.0), (2.0, math.inf),
             (2.0, -math.inf), (math.nan, 2.0)):
    print(divmod(a, b))

events = []
class A:
    def __divmod__(self, other):
        events.append('A.forward')
        return NotImplemented
    def __rdivmod__(self, other):
        events.append('A.reflected')
        return 'A result'
class B(A):
    def __rdivmod__(self, other):
        events.append('B.reflected')
        return ['B result']
print(divmod(A(), B()), events)
events.clear()
print(divmod(7, A()), events)
events.clear()
try:
    divmod(A(), A())
except TypeError as e:
    print(type(e).__name__, str(e), events)

class I(int):
    def __floordiv__(self, other):
        raise ValueError('not a divmod slot')
    def __mod__(self, other):
        raise ValueError('not a divmod slot')
print(divmod(I(17), I(3)), divmod(17, I(3)))
class Custom(int):
    def __divmod__(self, other):
        return other
result = []
print(divmod(Custom(3), result) is result)

for fn in (lambda: divmod(), lambda: divmod(1), lambda: divmod(1, 2, 3),
           lambda: divmod(a=1, b=2), lambda: divmod(1, 0),
           lambda: divmod(1.0, 0.0), lambda: divmod('x', 1),
           lambda: divmod(10**1000, 1.0)):
    try:
        fn()
    except Exception as e:
        print(type(e).__name__, str(e))
