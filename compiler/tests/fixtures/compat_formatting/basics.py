print(f'plain {{braces}} {None} {True} {17} {-0.0}')
text = 'é🙂한'
print(f'{text!s}|{text!r}|{text!a}')
print(f'{text:🦀>7.2s}|{text:05s}|{text:^8.1}')
print(f'{1234567:,d}|{-17:#010x}|{True:04d}')
print(f'{1.25:.2f}|{-0.0:+08.2f}|{1e-8:_}|{1e20:_}')
width = 7
precision = 2
print(f'{1.2345:{width}.{precision}f}')
print(f'{text=}', f'{width = :04d}')
print(repr([text, b'\xff', (1,)]), ascii(text), format(True, '^5'))
