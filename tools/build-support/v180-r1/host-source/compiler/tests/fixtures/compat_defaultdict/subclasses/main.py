from _collections import defaultdict
log = []
class Child(defaultdict):
    def __setitem__(self, key, value):
        log.append(('set', key, value))
        super().__setitem__(key, value + 10)
    def __missing__(self, key):
        log.append(('missing', key))
        return super().__missing__(key)
c = Child(lambda: 3)
print('child', c['x'], c['x'], log, c.default_factory is not None)
c.note = 'actual dict'
print('attributes', c.__dict__)
copy = c.copy()
print('child-copy', type(copy) is Child, copy['x'], copy.default_factory is c.default_factory)
class Shadow(defaultdict):
    __slots__ = ('default_factory',)
s = Shadow(int)
s.default_factory = list
print('shadow', s.default_factory is list, defaultdict.default_factory.__get__(s) is int, s['x'])
class Ignore(defaultdict):
    def __setitem__(self, key, value):
        log.append(('ignore', key, value))
i = Ignore(lambda: 7)
print('ignore', i['q'], i['q'], len(i))
class Entry:
    def __repr__(self):
        target.default_factory = int
        return 'entry'
target = defaultdict(list)
target['entry'] = Entry()
print('repr-order', target)
class Factory:
    def __call__(self):
        return 12
    def __repr__(self):
        return 'factory'
f = Factory()
print('object-factory', defaultdict(f)['x'], defaultdict(f))

held = None
def inserts():
    held['x'] = 42
    return 99
held = defaultdict(inserts)
print('insert-during-factory', held['x'], held['x'])
