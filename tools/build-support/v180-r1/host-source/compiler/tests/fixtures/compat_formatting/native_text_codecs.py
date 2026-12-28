class Text(str):
    def __str__(self):
        raise RuntimeError('the codec reads the Unicode payload')


text = Text('한글 café 😀')
encoded = text.encode(errors='surrogateescape')
print(encoded)
print(str.encode(text, ' UTF__8 ') == encoded)
print(encoded.decode(encoding='u8', errors='surrogateescape'))
print(bytes.decode(encoded, 'cp65001') == text)
print(text.encode('utf-8-sig').decode('utf_8_sig') == text)
print(b'\xef\xbb\xbf'.decode('utf_8_sig') == '')
print(''.encode('utf-8-sig'))
print('café'.encode('utf-8', 'unused-name'))
print(encoded.decode(errors='unused-name'))
print(b'caf\xe9'.decode('latin-1', errors='surrogateescape'))
print(b'\xf0x\xe2\x82'.decode(errors='replace'))
print(b'\xf0x\xe2\x82'.decode(errors='ignore'))
print(b'a\xffx'.decode('ASCII', 'replace'), b'a\xffx'.decode('ascii', 'ignore'))
print(str(b'caf\xe9', 'latin1'))
print(str(object=memoryview(b'abc'), encoding='ascii'))
print(str(bytearray(b'x\xff'), errors='replace'))
print(str(b'\xef\xbb\xbfhello', 'utf-8-sig'))
print(repr(str(b'', 'unused-encoding')))
decoded_subclass = str.__new__(Text, b'caf\xe9', 'latin-1')
print(type(decoded_subclass).__name__, repr(decoded_subclass))
try:
    str(b'\xf0\x9f', 'utf-8')
except UnicodeDecodeError as error:
    print(error.encoding, error.start, error.end, error.reason)

for operation in [
    lambda: 'x'.encode(errors=None),
    lambda: b'x'.decode(encoding=5),
    lambda: b'x'.decode('utf-8', encoding='utf8'),
    lambda: 'x'.encode('utf-8', 'strict', 'excess'),
    lambda: 'x'.encode(unknown='utf-8'),
    lambda: b'x'.decode(errors='str\0ict'),
    lambda: str('x', 'ascii'),
    lambda: str(1, errors='ignore'),
]:
    try:
        operation()
    except (TypeError, ValueError) as error:
        print(type(error).__name__, str(error))
