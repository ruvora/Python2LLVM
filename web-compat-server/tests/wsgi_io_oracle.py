"""Developer CPython 3.14 oracle. Never imported by a native server/app."""
import io
import sys
from pathlib import Path

def value(item):
    if isinstance(item, bytes):
        return 'b:' + item.hex()
    if isinstance(item, str):
        return 's:' + item.encode().hex()
    if isinstance(item, list):
        return '[' + ','.join(map(value, item)) + ']'
    return str(item)

def outcome(fn):
    try:
        return value(fn())
    except Exception as error:
        return type(error).__name__ + ':' + str(error)

def observations():
    out = []
    for name, limit in [('none', None), ('negative', -1), ('zero', 0), ('one', 1), ('two', 2), ('large', 999)]:
        for method in ['read', 'readline', 'readlines']:
            stream = io.BytesIO(b'a\nbb\nccc')
            result = outcome(lambda: getattr(stream, method)(limit))
            out.append(f'{method}_{name}\t{result}\t{value(stream.read())}')
    for name, item in [('float', 1.5), ('str', 'x'), ('huge', 10**42)]:
        for method in ['read', 'readline', 'readlines']:
            stream = io.BytesIO(b'abc')
            result = outcome(lambda: getattr(stream, method)(item))
            out.append(f'{method}_{name}\t{result}\t{value(stream.read())}')
    for name, body in [('empty', b''), ('binary', bytes([0,255,10,13,10,1])), ('tail', b'a\nb')]:
        stream = io.BytesIO(body)
        assert iter(stream) is stream
        result = value(list(stream))
        out.append(f'iterate_{name}\t{result}\t{value(stream.read())}')
    stream = io.StringIO()
    a = stream.write('가😀\n')
    b = stream.writelines(['a', '', 'β'])
    c = stream.flush()
    out.append(f'unicode_errors\t{value(a)},{value(b)},{value(c)}\t{stream.getvalue().encode().hex()}')
    for name, items in [('string', 'ab'), ('bad_list', ['first', b'bad', 'later']), ('noniter', 42)]:
        stream = io.StringIO()
        result = outcome(lambda: stream.writelines(items))
        out.append(f'writelines_{name}\t{result}\t{stream.getvalue().encode().hex()}')
    return out

if __name__ == '__main__':
    text = '\n'.join(observations()) + '\n'
    if len(sys.argv) > 1:
        Path(sys.argv[1]).parent.mkdir(parents=True, exist_ok=True)
        Path(sys.argv[1]).write_text(text, encoding='utf8')
    else:
        print(text, end='')
