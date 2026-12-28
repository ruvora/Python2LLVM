events = []
class C:
    __match_args__ = ('left', 'right')
    def __init__(self, left, right):
        self.left_value = left
        self.right_value = right
    @property
    def left(self):
        events.append('left')
        return self.left_value
    @property
    def right(self):
        events.append('right')
        return self.right_value
value = C(1, C(2, 3))
match value:
    case C(9, _):
        raise AssertionError('mismatch')
    case C(first, C(inner, last)) as selected:
        print(first, inner, last, selected is value, events)
events.clear()
match value:
    case C(left=left, right=right) if False:
        pass
    case C(right=C(2, 3)):
        print(left, right is value.right_value, events)
for item in [12, True, 'text', b'bytes', [1], (2,), {3: 4}, {5}]:
    match item:
        case int(number): result = ('int', number)
        case str(text): result = ('str', text)
        case bytes(binary): result = ('bytes', binary)
        case list(items): result = ('list', items)
        case tuple(items): result = ('tuple', items)
        case dict(items): result = ('dict', items)
        case set(items): result = ('set', items == {5})
    print(result)
class Meta(type):
    def __instancecheck__(cls, obj):
        events.append('instancecheck')
        return True
class Custom(metaclass=Meta):
    pass
events.clear()
match Custom():
    case Custom(): print('exact', events)
match object():
    case Custom(): print('custom', events)
class Missing:
    @property
    def field(self):
        raise AttributeError('missing')
match Missing():
    case Missing(field=found): raise AssertionError('missing field')
    case _: print('missing handled')
class Bad:
    __match_args__ = ('field', 4)
    @property
    def field(self):
        events.append('field')
        return 1
events.clear()
try:
    match Bad():
        case Bad(first, second): pass
except TypeError as error:
    print(events, str(error))
try:
    match value:
        case C(first, left=second): pass
except TypeError as error:
    print(str(error))
try:
    match 1:
        case int(first, second): pass
except TypeError as error:
    print(str(error))
class Invalid:
    __match_args__ = []
try:
    match Invalid():
        case Invalid(found): pass
except TypeError as error:
    print(str(error))
NotClass = 42
try:
    match value:
        case NotClass(): pass
except TypeError as error:
    print(str(error))
failure = KeyError('same')
class Broken:
    @property
    def field(self):
        raise failure
try:
    match Broken():
        case Broken(field=found): pass
except KeyError as error:
    print('same error', error is failure)
