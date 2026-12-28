print('empty', dict(), dict(extra=7))
print('zip', dict(zip(('a', 'b'), (1, 2))))
def pair(value):
    return (value, value * value)
print('map', dict(map(pair, (1, 2, 3))))
print('generator', dict((value, value + 10) for value in (1, 2, 3)))
original = {'same': [1], 'replace': 3}
copied = dict(original, replace=9, final=10)
print('copy', copied, copied is original, copied['same'] is original['same'])
class Dictionary(dict):
    pass
subclass = Dictionary((('x', 1), ('y', 2)))
print('subclass', type(dict(subclass)).__name__, dict(subclass, y=4))
events = []
class Mapping:
    def keys(self):
        events.append('keys')
        return ['a', 'b']
    def __getitem__(self, key):
        events.append(key)
        return key + '!'
print('mapping', dict(Mapping()), events)
for name, value in [('short', [('a',)]), ('long', [('a', 1, 2)]), ('scalar pair', [1]), ('not iterable', None)]:
    try:
        dict(value)
    except Exception as error:
        print(name, type(error).__name__, str(error))
try:
    dict([], [])
except TypeError as error:
    print('arity', str(error))
original_error = ValueError('source iterator')
class Failing:
    def __iter__(self):
        raise original_error
try:
    dict(Failing())
except ValueError as caught:
    print('callback identity', caught is original_error)
