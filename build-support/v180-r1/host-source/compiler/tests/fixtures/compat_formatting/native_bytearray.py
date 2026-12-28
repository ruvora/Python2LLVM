a = bytearray()
print(a, type(a).__name__, len(a), bool(a))
a.extend(b'abc')
a.append(255)
print(a, bytes(a), a[0], a[-1], a[::-1])
a[1] = 66
print(bytes(a), bytearray([65, 0, 255]), bytearray(3))
print(a.find(b'Bc'), a.find(255, 1), a.find(bytearray(b'a')), a.find(b'', 99), a.find(b'Bc', -3, -1))
it = iter(a)
print(type(it).__name__, iter(it) is it, next(it))
a.append(90)
print(list(it))
a.extend(a)
print(bytes(a))
def interrupted():
    yield 1
    raise ValueError('interrupted')
try:
    a.extend(interrupted())
except Exception as e:
    print(type(e).__name__, str(e), bytes(a))
for fn in (lambda: a.append(256), lambda: a[100], lambda: bytearray(-1), lambda: bytearray('x')):
    try:
        fn()
    except Exception as e:
        print(type(e).__name__, str(e))
a.clear()
print(a, len(a), bool(a))

a = bytearray(b'abaca')
translated = a.translate(b'x' * 256, delete=b'ac')
print(bytes(a), type(translated).__name__, bytes(translated), a.translate(None, b'b'))
same = a
a += bytearray(b'xy')
print(a is same, bytes(a))
a += memoryview(b'!')
print(bytes(a), int(bytearray(b'1010'), 2), int(bytearray(b'  -73 ')))

def concatenate(value):
    target = bytearray(b'a')
    target += value

def concatenate_self():
    target = bytearray(b'a')
    target += target

for fn in (
    lambda: a.translate(b'short'),
    lambda: a.translate(None, memoryview(b'abc')[::-1]),
    lambda: concatenate([1]),
    lambda: concatenate(memoryview(b'abc')[::-1]),
    concatenate_self,
    lambda: int(bytearray(b'\xc3\xa9')),
):
    try:
        fn()
    except Exception as error:
        print(type(error).__name__, str(error))
