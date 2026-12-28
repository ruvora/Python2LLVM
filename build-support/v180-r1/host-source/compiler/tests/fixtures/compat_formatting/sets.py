a = {1, True, 1.0, 2}
b = frozenset([1, 2])
print(type(a).__name__, type(b).__name__, len(a), len(b), bool(a), bool(set()))
print(1 in a, 3 not in a, a == b, b == a, a != b)
print({1} < a, a >= {1}, {1, 2} <= b, b > {1}, set() <= b)
print(set(), frozenset(), {1}, frozenset([1]))

result = a | {3}
print(len(result), 1 in result, 2 in result, 3 in result, type(result).__name__)
print(a & {2, 3} == {2}, a - {2} == {1}, a ^ {2, 3} == {1, 3})
print(type(b | {3}).__name__, type(a | b).__name__)
alias = a
a |= {3}
print(a is alias, len(alias), 3 in alias)
a &= {2, 3}
print(a is alias, a == {2, 3})
a ^= {2, 4}
print(a is alias, a == {3, 4})
a -= {4}
print(a is alias, a == {3})
frozen_alias = b
b |= {3}
print(type(b).__name__, len(b), len(frozen_alias), b is frozen_alias)

a.add(4)
a.discard(9)
a.remove(3)
print(a == {4})
a.update([5, 6])
print(len(a), a.issubset([4, 5, 6, 7]), a.issuperset([4]), a.isdisjoint([8]))
copy = a.copy()
a.clear()
print(len(a), len(copy), copy == {4, 5, 6}, copy is a)
print(frozen_alias.copy() is frozen_alias, frozenset(frozen_alias) is frozen_alias)

iterator = iter(copy)
next(iterator)
copy.add(7)
try:
    next(iterator)
except RuntimeError as error:
    print(error)

try:
    a.remove(99)
except KeyError as error:
    print(error.args)
