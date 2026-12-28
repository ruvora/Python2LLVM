def attempt(name, action):
    try:
        action()
        print(name, 'ok')
    except Exception as error:
        print(name, type(error).__name__, str(error))

attempt('zero', lambda: type())
attempt('one-keyword', lambda: type(17, flag=1))
attempt('two', lambda: type('C', ()))
attempt('four', lambda: type('C', (), {}, 1))
attempt('all-keywords', lambda: type(name='C', bases=(), namespace={}))
attempt('bad-name', lambda: type(17, (), {}))
attempt('null-name', lambda: type('C\0x', (), {}))
attempt('bad-bases', lambda: type('C', [], {}))
attempt('bad-namespace', lambda: type('C', (), []))
attempt('bad-base-int', lambda: type('C', (17,), {}))
attempt('bad-base-object', lambda: type('C', (object(),), {}))
attempt('keyword', lambda: type('C', (), {}, flag=1))
attempt('new-zero', lambda: type.__new__())
attempt('new-one', lambda: type.__new__(type))
attempt('new-bad-meta', lambda: type.__new__(17, 'C', (), {}))
attempt('new-bad-type', lambda: type.__new__(object, 'C', (), {}))
attempt('new-five', lambda: type.__new__(type, 'C', (), {}, 1))

class BadInit(type):
    def __init__(cls, *args, **keywords):
        return 17
BadBase = type.__new__(BadInit, 'BadBase', (), {})
attempt('bad-init', lambda: type('C', (BadBase,), {}))

class Left(type):
    pass
class Right(type):
    pass
class A(metaclass=Left):
    pass
class B(metaclass=Right):
    pass
attempt('conflict', lambda: type('C', (A, B), {}))

class Entry:
    def __mro_entries__(self, bases):
        raise RuntimeError('direct type must not resolve this')
attempt('mro-entries', lambda: type('C', (Entry(),), {}))
attempt('mro-before-conflict', lambda: type('C', (A, B, Entry()), {}))
