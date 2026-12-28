import sys
from _io import BufferedReader, BufferedWriter, BytesIO, IncrementalNewlineDecoder
from _io import TextIOWrapper, open

reader = BufferedReader(BytesIO(b'abcdefgh'), 4)
print(reader.read(2), reader.tell(), reader.seek(1, 1), reader.read(3))
reader.close()
print(reader.closed)
target = BytesIO()
writer = BufferedWriter(target, 5)
print(writer.write(b'ab'), writer.tell(), target.getvalue())
writer.flush()
print(target.getvalue())

text = TextIOWrapper(BytesIO('가\r\n🐍\r끝'.encode()), encoding='utf-8', newline=None)
print(text.encoding, text.errors, repr(text.readline()), repr(text.read(1)), repr(text.read()))
text.seek(0)
print(repr(text.read()))
text.close()
print(text.closed)

decoder = IncrementalNewlineDecoder(None, True)
print(repr(decoder.decode('a\r')), repr(decoder.decode('\nb\r', True)), decoder.newlines)
decoder.reset()
print(decoder.newlines)

path = sys.argv[0] + '.native-io-layer-test'
with open(path, 'w', encoding='utf-8', newline='\n') as file:
    print(file.write('한글\n'))
with open(path, 'rb', buffering=0) as file:
    print(file.read())
