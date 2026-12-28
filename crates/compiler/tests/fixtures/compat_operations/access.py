big = 9007199254740993
print(big > 9007199254740992.0, -1 > -1.5, -1 < -0.5)
value = 1
print(1 < 2 < 3, 1 > 2 < 3, None is None, value is not None)
values = [1, 2, 3, 4]
alias = values
values[-1] = 9
print(alias, values[-2], values[::-1], values[1:4:2])
print('a한🙂z'[::-2], b'\x00\xff\x80A'[-2], b'\x00\xff\x80A'[::-1])
mapping = {'first': 1, 'second': 2}
mapping['first'] = 7
print(mapping['first'], 'first' in mapping, 'missing' not in mapping)
print([1, 'x'] == [True, 'x'], {'x': 1} == {'x': True})
print('한' in 'a한🙂', b'\xff\x80' in b'\x00\xff\x80', 255 in b'\xff')
print(0 or 7, 1 and 8, 3 if [] else 4)
