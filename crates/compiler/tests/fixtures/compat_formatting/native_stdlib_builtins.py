print(ord('a'), ord('한'), ord('😀'), ord(b'\xff'), ord(bytearray(b'z')))
print(chr(0xAC00), chr(0x1F600), chr(True) == '\x01')
class Index:
    def __index__(self):
        return 90
print(chr(Index()))
print([value.isidentifier() for value in ('word', '한글', 'e\u0301', '0x', '', 'a-b', '𐐀')])
print(str.isidentifier('word'), 'word'.isidentifier.__name__)

events = []
def score(value):
    events.append(value)
    return len(value)
print(min('aa', 'b', 'c', key=score), events)
events.clear()
print(max(iter(['a', 'bc', 'de']), key=score), events)
print(min([], key=1, default='empty'), min(1, -1), max([-4, 8]))

class D(dict):
    def __init__(self):
        events.append('init')
    def __setitem__(self, key, value):
        events.append(key)
        dict.__setitem__(self, key, value)

shared = []
events.clear()
mapping = D.fromkeys(iter(['b', 'a', 'b']), shared)
print(type(mapping) is D, list(mapping), events)
print(mapping['a'] is shared, mapping['b'] is shared)
print(dict.fromkeys([3, 2, 3]), {}.fromkeys([1, 1], 2))

for call in (lambda: ord('ab'), lambda: ord(1), lambda: chr(10**50),
             lambda: ord(c='x'), lambda: chr(), lambda: min(), lambda: max([]),
             lambda: min(1, 2, default=3), lambda: max([1], key=1),
             lambda: dict.fromkeys(), lambda: dict.fromkeys([], 1, 2)):
    try:
        call()
    except Exception as error:
        print(type(error).__name__, str(error))
