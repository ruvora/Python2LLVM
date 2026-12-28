import _sre
pattern, flags, code, count, names, indices = ('(a)', 32, [14, 8, 1, 1, 1, 1, 0, 97, 0, 17, 0, 16, 97, 17, 1, 1], 1, {}, (None, None))
p = _sre.compile(pattern, flags, code, count, names, indices)
m = p.match('a')
def report(callback):
    try:
        callback()
    except (TypeError, IndexError, AttributeError, OverflowError, RuntimeError) as error:
        print(type(error).__name__, str(error))
report(lambda: p.match())
report(lambda: p.match(1))
report(lambda: p.match(b'a'))
report(lambda: p.match('a', pos='bad'))
report(lambda: p.match('a', bad=1))
report(lambda: p.match('a', 0, pos=1))
report(lambda: p.match('a', 0, 1, 2))
report(lambda: m.group(2))
report(lambda: m.group(-1))
report(lambda: m.group(1.0))
report(lambda: m.group('missing'))
report(lambda: m.start(group=1))
report(lambda: m.end(group=1))
report(lambda: m.span(group=1))
report(lambda: type(p)())
report(lambda: type(m)())
report(lambda: _sre.compile())
report(lambda: _sre.compile('', 0, (), 0, {}, ()))
report(lambda: _sre.compile('', 0, [1], 0, [], ()))
report(lambda: _sre.compile('', 0, [1], 0, {}, []))
report(lambda: _sre.compile('', 0, [], 0, {}, ()))
for obj, name in [(p, 'flags'), (p, 'pattern'), (p, 'search'), (p, 'other'), (m, 'regs'), (m, 'string'), (m, 'other')]:
    report(lambda: setattr(obj, name, 1))
    report(lambda: delattr(obj, name))
try:
    class Invalid(type(p)):
        pass
except TypeError as error:
    print(type(error).__name__, str(error))
class Index:
    def __index__(self):
        print('index callback')
        return 0
print(p.match('a', Index()).group(), m.group(Index()))
