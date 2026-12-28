from _io import BytesIO, StringIO, _IOBase, UnsupportedOperation

with BytesIO(b'one\ntwo\x00\xff') as binary:
    print(binary.readable(), binary.writable(), binary.seekable())
    print(binary.readline(2), binary.tell(), list(binary))
    print(binary.seek(12), binary.write(bytearray(b'!')), binary.getvalue())
    print(binary.truncate(4), binary.tell(), binary.getvalue())
print(binary.closed)
try:
    binary.read()
except ValueError as error:
    print(type(error).__name__)

text = StringIO('α\r\n🐍\r끝', newline=None)
print(repr(text.getvalue()), text.readline(), text.tell())
print(text.read(1), text.readline(), text.read())
print(text.seek(0, 2), text.write('한\r\n글'), repr(text.getvalue()))

class Derived(BytesIO):
    pass

result = Derived(b'O')
print(type(result).__name__, result.read())
base = _IOBase()
print(base.closed, base.readable(), base.writable(), base.seekable())
try:
    base.seek(0)
except UnsupportedOperation as error:
    print(isinstance(error, OSError), isinstance(error, ValueError))
base.close()
print(base.closed)
