for spec, value in (
    ('%', 1), ('%q', 1), ('%é', 1), ('%q', ()),
    ('%s', (1, 2)), ('%s %s', 1), ('%(x)s', 1),
    ('%(x)s', []), ('%(x)s', b''), ('%(missing)s', {}),
    ('%d', 'x'), ('%x', 1.2), ('%c', 'ab'), ('%c', -1),
    ('%*s', ('width', 'x')), ('%.*s', (True, 'abc')),
    ('%999999999999999999999s', 'x'), ('%.999999999999999999999s', 'x'),
):
    try:
        print('ok', spec % value)
    except (TypeError, ValueError, OverflowError, KeyError) as error:
        print(type(error).__name__, str(error))

events = []

class Item:
    def __str__(self):
        events.append('str')
        return 'first'
    def __index__(self):
        events.append('index must not run for width')
        return 5

item = Item()
try:
    print('%s %*s' % (item, item, 'x'))
except TypeError as error:
    print(error)
print(events)

class FailedInt:
    def __int__(self):
        raise TypeError('converted failure')

try:
    print('%d' % FailedInt())
except TypeError as error:
    print(error)

original = ValueError('original')

class FailedFloat:
    def __float__(self):
        raise original

try:
    print('%f' % FailedFloat())
except ValueError as error:
    print(error is original, error)
