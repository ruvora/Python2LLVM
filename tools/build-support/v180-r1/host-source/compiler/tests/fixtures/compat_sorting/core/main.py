def check(name, values, **options):
    answer = sorted(values, **options)
    print(name, answer, values, answer is values, type(answer) is list)

check('empty', [])
check('numbers', [3, -2, True, 1.0, False, -0.0, 0, 2**200, -2**200])
check('reverse', [True, 1, 1.0, False, 0, -0.0], reverse=True)
check('infinity', [2**200, 1e309, -2**200, -1e309, 0])
check('text', ['한', 'a', '🚀', '가', '', 'a\0b', 'a'])
check('bytes', [b'a', b'', b'\xff', b'a\0', b'a'], reverse=True)

class Row:
    def __init__(self, name, score):
        self.name = name
        self.score = score

rows = [Row('a', 2), Row('b', 1), Row('c', 2), Row('d', 1)]
for reverse in [False, True]:
    answer = sorted(rows, key=lambda row: row.score, reverse=reverse)
    print('stable', reverse, [row.name for row in answer], answer[0] is rows[0])

# Same data/key protocol as collections.Counter.most_common(None).
counts = {'b': 2, 'a': 2, 'c': 1}
print('counter', sorted(counts.items(), key=lambda item: item[1], reverse=True))

# Same value collection and ordering check as enum.EnumType.__new__.
members = [Row('third', 3), Row('first', 1), Row('second', 2)]
values = [member.score for member in members]
print('enum', values != sorted(values), sorted(values))
token = object()
print('singleton', sorted([token])[0] is token)
print('empty-key', sorted([], key=17))
