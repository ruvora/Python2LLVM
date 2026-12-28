from _collections import defaultdict
print('type', defaultdict.__name__, defaultdict.__module__, issubclass(defaultdict, dict))
d = defaultdict(list, [('a', [1])], extra=2)
print('factory', d.default_factory is list, d.get('absent'), list(d))
d['a'].append(3)
d['new'].append(4)
print('values', d, d['new'] is d['new'])
c = d.copy()
print('copy', type(c) is defaultdict, c is d, c.default_factory is list, c['a'] is d['a'])
left = d | {'extra': 7, 'right': 8}
right = {'a': 9, 'first': 1} | d
print('union', left, right, left.default_factory is list, right.default_factory is list)
reduced = d.__reduce__()
print('reduce', reduced[0] is defaultdict, reduced[1][0] is list, reduced[2], reduced[3], list(reduced[4]))
alias = defaultdict[str, list]
print('alias', alias.__origin__ is defaultdict, alias.__args__ == (str, list))
member = defaultdict.__dict__['default_factory']
print('member', type(member).__name__, member.__objclass__ is defaultdict, member.__name__, repr(member), member.__doc__)
d.default_factory = 42
print('arbitrary', d.default_factory)
del d.default_factory
del d.default_factory
print('delete', d.default_factory)
d.__init__(int, {'again': 3})
print('reinit', d.default_factory is int, d['zero'], d['again'], d['extra'])
d.__init__()
print('reset', d.default_factory, list(d))
x = defaultdict(None)
x['self'] = x
print('recursive', x)
y = defaultdict(None)
y.default_factory = y
print('factory-cycle', y)

a = defaultdict(int, a=1)
b = defaultdict(list, b=2)
print('reverse-two', b.__ror__(a), b.__ror__(a).default_factory is int)
