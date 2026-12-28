d = {'a': 1, 'b': 2}
keys, values, items = d.keys(), d.values(), d.items()
print(type(keys).__name__, type(values).__name__, type(items).__name__)
print(keys is d.keys(), values is d.values(), items is d.items())
print(len(keys), bool(values), keys == d.keys(), values == d.values(), values == values)
d['a'] = 11
d['c'] = 3
print(list(keys), list(values), list(items))
print('a' in keys, 11 in values, ('a', 11) in items, ['a', 11] in items, ('x', []) in items)
vi = iter(values)
ii = iter(items)
print(type(vi).__name__, type(ii).__name__, type(iter(keys)).__name__)
print(next(vi), next(ii))
d['b'] = 22
print(next(vi), next(ii), list(vi), list(ii))
print(list(keys.__reversed__()), list(values.__reversed__()), list(items.__reversed__()))
print(type(keys.__reversed__()).__name__, type(values.__reversed__()).__name__, type(items.__reversed__()).__name__)
print(type(type(keys).__iter__).__name__, type(type(keys).__reversed__).__name__, type(type(iter(keys)).__length_hint__).__name__)
proxy = keys.mapping
print(type(proxy).__name__, proxy is keys.mapping, proxy['a'])
d['a'] = 31
print(proxy['a'], len(proxy))
print(list(proxy.keys()), list(proxy.values()), list(proxy.items()))
print(proxy.keys.__self__ is proxy, proxy.keys.__module__, proxy.keys.__qualname__)
try:
    proxy['a'] = 100
except TypeError as e:
    print(type(e).__name__, str(e))
del d['b']
print(list(keys), list(values), list(items), len(keys))
print(repr(keys), repr(values), repr(items))
print(dict.keys(d).__class__ is type(keys), dict.items(d).__class__ is type(items))
class D(dict):
    def __iter__(self):
        raise ValueError('subclass iter must not execute')
    def __len__(self):
        raise ValueError('subclass len must not execute')
    def __getitem__(self, key):
        raise ValueError('subclass getitem must not execute')
sub = D(a=7)
print(list(sub.keys()), list(sub.values()), list(sub.items()), len(sub.keys()))
sub['a'] = 8
print(list(sub.values()))
class Custom(dict):
    def keys(self):
        return ['custom keys']
custom_proxy = type(proxy)(Custom())
print(custom_proxy.keys())
recursive = {}
rv = recursive.values()
recursive['self'] = rv
print(repr(rv))
for method_name in ('keys', 'values', 'items'):
    changed = {'a': 1, 'b': 2, 'c': 3}
    reverse = getattr(changed, method_name)().__reversed__()
    changed.popitem()
    changed['d'] = 4
    print('popitem', method_name, list(reverse))
    changed = {'a': 1, 'b': 2, 'c': 3}
    reverse = getattr(changed, method_name)().__reversed__()
    del changed['c']
    changed['d'] = 4
    print('delete', method_name, list(reverse))
