for spec in ('%s', '%r', '%a', '%8.3s', '%-8.2s'):
    print(spec % '한🙂é')
for spec in ('%d', '%+08d', '%#010x', '%-#12.6o', '%.0d', '%u'):
    print(spec % -123)
for spec in ('%f', '%#.0f', '%+012.3e', '%-15.4g', '%G'):
    print(spec % 1.25)
print('%*.*s' % (8, 3, 'abcdef'))
print('%*s' % (-8, 'x'))
print('%.*s' % (-1, 'abc'))
print('%c/%c' % (65, '🙂'))
print('%% %(x)s %(n)04d' % {'x': 'ok', 'n': 7})
print('%((nested))s' % {'(nested)': 'key'})
print('no placeholder' % {})

events = []

class Item:
    def __str__(self):
        events.append('str')
        return 'é'
    def __repr__(self):
        events.append('repr')
        return "'é'"
    def __int__(self):
        events.append('int')
        return 7
    def __index__(self):
        events.append('index')
        return 65
    def __float__(self):
        events.append('float')
        return 1.25
    def __rmod__(self, other):
        events.append('must not call reflected')
        return 'wrong'

item = Item()
print('%s %r %a' % (item, item, item))
print('%d %x %f %c' % (item, item, item, item))
print(events)

class Mapping:
    def __getitem__(self, key):
        events.append('get:' + key)
        return item

events.clear()
print('%(x)s %(y)r' % Mapping())
print(events)
