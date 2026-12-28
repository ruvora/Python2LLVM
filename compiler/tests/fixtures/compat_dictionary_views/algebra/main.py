d = {'a': 1, 'b': 2}
k = d.keys()
i = d.items()
print(k == {'a', 'b'}, {'a', 'b'} == k, k != {'a'}, k == ['a', 'b'])
print(k < {'a', 'b', 'c'}, k <= {'a', 'b'}, k > {'a'}, k >= {'a', 'b'})
print(k | ['c'] == {'a', 'b', 'c'}, ['c'] | k == {'a', 'b', 'c'})
print(k & ['a', 'c'] == {'a'}, ['a', 'c'] & k == {'a'})
print(k - ['b'] == {'a'}, ['b', 'c'] - k == {'c'})
print(k ^ ['b', 'c'] == {'a', 'c'}, ['b', 'c'] ^ k == {'a', 'c'})
print(k.isdisjoint(['c']), k.isdisjoint(['a']), k.isdisjoint(k), {}.keys().isdisjoint({}.keys()))
print(i == {('a', 1), ('b', 2)}, i < {('a', 1), ('b', 2), ('c', 3)})
print(i & [('a', 1), ('c', 3)] == {('a', 1)})
print(i | [('c', 3)] == {('a', 1), ('b', 2), ('c', 3)})
print(i ^ {'a': 1, 'b': 3}.items() == {('b', 2), ('b', 3)})
u = {'a': [1], 'b': [2]}
print(('a', [1]) in u.items(), u.items() == {'b': [2], 'a': [1]}.items())
print(u.items() ^ {'a': [1], 'b': [2]}.items() == set())
print(u.items() & [('absent', [])] == set())
class Eq:
    def __eq__(self, other):
        print('eq', other)
        return other == 10
e = Eq()
observed = {'x': e}
print(10 in observed.values(), ('x', 10) in observed.items())
print(e in observed.values(), ('x', e) in observed.items())
class Iter:
    def __iter__(self):
        print('iter')
        yield 'a'
        print('again')
        yield 'c'
print(k & Iter() == {'a'})
print(k.isdisjoint(Iter()))
class ClearOnEq:
    def __eq__(self, other):
        changing.clear()
        return False
changing = {'x': ClearOnEq()}
try:
    print(99 in changing.values())
except RuntimeError as e:
    print('callback mutation', str(e))
class RemoveLater:
    def __eq__(self, other):
        right.pop('b')
        return True
left = {'a': RemoveLater()}
right = {'a': object(), 'b': 20}
print(left.items() ^ right.items() == set(), list(right))
