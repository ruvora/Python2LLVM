from _collections import defaultdict

def report(label, function):
    try:
        print(label, 'ok', function())
    except Exception as error:
        print(label, type(error).__name__, str(error))
report('invalid', lambda: defaultdict(42))
report('arity', lambda: defaultdict(int, {}, {}))
report('source', lambda: defaultdict(int, 42))
report('missing', lambda: defaultdict(None)['key'])
d = defaultdict(int)
report('missing-arity', lambda: d.__missing__())
report('missing-keyword', lambda: d.__missing__(key='x'))
report('copy-arity', lambda: d.copy(1))
report('copy-keyword', lambda: d.copy(x=1))
report('no-dict', lambda: getattr(d, '__dict__'))
report('immutable', lambda: setattr(defaultdict, 'new', 1))
try:
    d.__init__(list, {}, {})
except TypeError:
    print('published-before-error', d.default_factory is list)
try:
    d.__init__(42)
except TypeError:
    print('invalid-preserved', d.default_factory is list)
d.default_factory = 42
report('late-noncallable', lambda: d['x'])
print('not-inserted', len(d))
class Fail:
    def __call__(self):
        raise ValueError('factory failure')
e = defaultdict(Fail())
report('factory-error', lambda: e['x'])
print('factory-no-insert', len(e))
