from types import MemberDescriptorType

def attempt(label, function):
    try:
        function()
        print(label, 'ok')
    except (TypeError, ValueError, AttributeError) as error:
        print(label, type(error).__name__, str(error))
for label, slots in [('none', None), ('integer', 1), ('element', (1,)), ('empty string', ''), ('space', ('bad name',)), ('digit', ('1bad',))]:
    attempt(label, lambda: type('C', (), {'__slots__': slots}))
attempt('conflict', lambda: type('C', (), {'__slots__': ('x',), 'x': 1}))
class Normal:
    pass
for name in ['__dict__', '__weakref__']:
    attempt('inherited '+name, lambda: type('C', (Normal,), {'__slots__': (name,)}))
class A:
    __slots__ = ('x',)
class B:
    __slots__ = ('y',)
attempt('layout conflict', lambda: type('C', (A, B), {}))
a = A()
attempt('missing', lambda: a.x)
attempt('new attribute', lambda: setattr(a, 'other', 1))
attempt('wrong receiver', lambda: A.x.__get__(Normal()))
attempt('none none', lambda: A.x.__get__(None, None))
attempt('descriptor constructor', lambda: MemberDescriptorType())
A.x = 'class attribute'
attempt('readonly', lambda: setattr(a, 'x', 1))
attempt('metaclass slots', lambda: type('M', (type,), {'__slots__': ('x',)}))
member = B.y
for name in ['__doc__', '__name__', '__qualname__', '__objclass__', '__get__', 'unknown']:
    attempt('member set '+name, lambda: setattr(member, name, 1))
    attempt('member delete '+name, lambda: delattr(member, name))
attempt('get arity0', lambda: member.__get__())
attempt('get arity3', lambda: member.__get__(B(), B, 1))
attempt('set arity1', lambda: member.__set__(B()))
attempt('delete arity0', lambda: member.__delete__())
