s = slice(1, 7, 2)
print(s, s.start, s.stop, s.step, type(s) is slice)
print(slice(None, None, -1).indices(5), s.indices(10**60))
print([0, 1, 2, 3, 4][s], (0, 1, 2, 3, 4)[s], 'abcde'[s], b'abcde'[s])
print(slice(1, 7, 2) == s, slice(0, 7, 2) < s)

class View:
    def __getitem__(self, key):
        return isinstance(key, slice), key.start, key.stop, key.step
    def __setitem__(self, key, value):
        print('set', key, value)
    def __delitem__(self, key):
        print('delete', key)

view = View()
print(view[1::3], view[s])
view[:4] = [1, 2]
del view[::2]

class L(list):
    def __getitem__(self, key):
        return ('get', super().__getitem__(key))
    def __setitem__(self, key, value):
        print('list set', key)
        super().__setitem__(key, value)
    def __delitem__(self, key):
        print('list delete', key)
        super().__delitem__(key)

values = L([1, 2, 3, 4])
print(values[s], values[::-1], list.__getitem__(values, s))
values[:2] = [10, 11]
del values[slice(1, 2)]
print(list(values))
parts = []
parts.append(slice(parts))
print(parts)

def readonly():
    s.start = 3
for fn in (lambda: slice(), lambda: slice(stop=1), lambda: s.indices(-1),
           lambda: slice(1, 3, 0).indices(5), lambda: s.indices(), readonly):
    try:
        fn()
    except Exception as error:
        print(type(error).__name__, str(error))
