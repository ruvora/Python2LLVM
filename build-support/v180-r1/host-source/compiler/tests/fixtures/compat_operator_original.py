import operator
import _operator
from builtins import abs as original_abs

print(operator.__name__, operator.index is _operator.index)
print(operator.__index__ is operator.index, operator.__add__ is operator.add)
print(operator.index(True), operator.index(123456789012345678901234567890))
print(operator.add(20, 22), operator.length_hint([1, 2, 3]))
print(operator.itemgetter.__name__, operator.methodcaller.__name__, operator.attrgetter.__name__)
fetch = operator.itemgetter(1)
print(fetch([10, 42, 30]))
append = operator.methodcaller('append', 7)
values = []
print(append(values), values)
print(original_abs(-123456789012345678901234567890), original_abs(True), original_abs(-0.0))
class Absolute:
    def __abs__(self):
        return 'actual-custom-abs'
print(original_abs(Absolute()), operator.abs(Absolute()))
print(_operator.index.__self__ is _operator)
print('original-operator-ok')
