class S(str):
    pass

original = 'missing attribute payload'
print('missing string default', getattr(original, 'real', 'fallback'))
try:
    original.real
except AttributeError as error:
    print('missing string payload', str(error), error.name, error.obj is original)

for source in ['', None, '한글🙂', 17, b'bytes']:
    value = S(source)
    print('construct', type(value).__name__, type(str(value)).__name__, str.__str__(value), str.__repr__(value), len(value), str.__len__(value))

value = S('loaded')
value.own = 42
dictionary = value.__dict__
dictionary['manual'] = 'kept'
print('before init', str.__str__(value), value.own, value.manual, dictionary is value.__dict__)
print('reinit', str.__init__(value, 'changed'), str.__str__(value), value.own, value.__dict__ is dictionary)
print('new identity', str.__new__(S, value) is value, type(str.__new__(S, value)).__name__)
print('exact conversion', type(str(value)).__name__, str(value) is value)

for other in ['loaded', S('loaded'), S('different'), 'different']:
    print('compare', value == other, other == value, value != other, other != value)
print('order', S('a') < 'b', 'a' <= S('a'), S('z') > S('b'), 'z' >= S('z'))
lowered = S('_Strict_AbC123!').lower()
print('ascii lower', type(lowered).__name__, lowered)

for result in [value[0], value[:], value.strip(), value.replace('o', 'O'), str.__str__(value), str.__repr__(value), str.__format__(value, '>8')]:
    print('exact result', type(result).__name__, result)
print('search', value.find(S('oad')), value.startswith(S('loa')), value.count(S('d')))
print('bound receiver', value.find.__self__ is value, value.startswith.__self__ is value, value.join.__self__ is value)
joined = S('|').join([S('a'), '한', S('b')])
print('join', type(joined).__name__, joined)

for mode in ['unsafe object new', 'wrong class']:
    try:
        if mode == 'unsafe object new':
            object.__new__(S)
        else:
            str.__new__(int, 'x')
    except TypeError as error:
        print(mode, str(error))
