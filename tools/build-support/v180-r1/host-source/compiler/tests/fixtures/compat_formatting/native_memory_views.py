data = b'abcdef'
view = memoryview(data)
print(type(view).__name__, view.obj == data, type(memoryview.obj).__name__)
print(len(view), bool(view), view.format, view.ndim, view.itemsize, view.nbytes)
print(view.shape, view.strides, view.contiguous, view.c_contiguous, view.f_contiguous)
tail = view[::-2]
print(tail.tolist(), bytes(tail), tail[-1], tail.strides, tail.contiguous)
print(bytes(tail[::-1]), bytes(view[6:10]), bool(view[6:10]))
it = iter(view)
print(type(it).__name__, iter(it) is it, next(it), list(it))

def failure(action):
    try:
        action()
    except Exception as error:
        print(type(error).__name__, str(error))

def overwrite(target, key, value):
    target[key] = value

failure(lambda: overwrite(view, 0, 65))
failure(lambda: tail[9])
failure(lambda: tail.cast('I'))
failure(lambda: view.cast('I'))

source = bytearray(b'\x01\x01\x01\x01\x02\x02\x02\x02')
original = memoryview(source)
words = original.cast('I')
copied = memoryview(words)
mirror = copied.toreadonly()
copied.release()
print(original.obj is source, words.obj is source, mirror.obj is source, mirror.readonly)
print(words.format, words.shape, words.strides, words.nbytes, words.tolist())
words[1] = 0x03030303
print(mirror.tolist(), bytes(source))
source[0] = 9
with words.cast('B') as bytes_view:
    print(original[0], bytes(bytes_view))
failure(lambda: overwrite(mirror, 0, 2))
failure(lambda: source.append(0))
failure(source.clear)
source.extend(b'')
original.release()
words.release()
failure(lambda: source.append(0))
print(mirror.tolist()[1])
mirror.release()
print(mirror.release())
failure(lambda: mirror.obj)
failure(lambda: bytes(mirror))
failure(lambda: len(mirror))
source.append(0)
print(len(source))

with memoryview(source) as current:
    print(current.obj is source)
failure(lambda: len(current))
source.clear()
print(bytes(source))

try:
    class Subclass(memoryview):
        pass
except TypeError as error:
    print(str(error))
