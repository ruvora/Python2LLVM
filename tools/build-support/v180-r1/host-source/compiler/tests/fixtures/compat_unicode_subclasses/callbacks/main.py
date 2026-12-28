events = []

class Constructed(str):
    def __new__(cls, source):
        events.append(('new', source))
        value = str.__new__(cls, source)
        value.created = 'new field'
        return value

    def __init__(self, source):
        events.append(('init', source, str.__str__(self)))
        self.initialized = 'init field'

value = Constructed('payload')
print('construction order', events, type(value).__name__, str.__str__(value), value.created, value.initialized)
events.clear()
try:
    str.__init__(value, 'changed')
except TypeError as error:
    print('base reinit error', str(error), str.__str__(value), events)

class Override(str):
    def __str__(self):
        events.append('str')
        return 'custom-string'

    def __repr__(self):
        events.append('repr')
        return 'custom-repr'

    def __len__(self):
        events.append('len')
        return 99

    def __format__(self, spec):
        events.append(('format', spec))
        return 'custom-format:' + spec

custom = Override('payload')
events.clear()
print('overrides', str(custom), repr(custom), len(custom), format(custom, '>8'), events)
events.clear()
print('base bypass', str.__str__(custom), str.__repr__(custom), str.__len__(custom), str.__format__(custom, '>9'), events)
events.clear()
print('native methods', custom.find('load'), custom.startswith('pay'), custom.count('a'), custom.join([Override('a'), Override('b')]), events)
events.clear()
print('constructor conversion', str.__new__(Constructed, custom), events)
events.clear()
print('fstring conversion', f'{custom!s:>15}', f'{custom!r}', events)

class Descriptor:
    def __get__(self, instance, owner):
        events.append(('get', owner.__name__))
        return str.__str__(instance)

    def __set__(self, instance, source):
        events.append(('set', source))
        instance.saved = source

class Observed(str):
    field = Descriptor()

observed = Observed('stored')
events.clear()
observed.field = 19
print('descriptor', observed.field, observed.saved, str.__str__(observed), events)

class MethodOverride(str):
    def find(self, needle):
        events.append(('custom find', needle))
        return 123

events.clear()
print('method override', MethodOverride('payload').find('load'), events)
plain = Constructed('plain')
plain.find = lambda needle: 'instance method:' + needle
events.clear()
print('instance method shadow', plain.find('load'), events)

marker = ValueError('same conversion exception')
class Raising(str):
    def __str__(self):
        events.append('raise')
        raise marker

events.clear()
try:
    str(Raising('immutable'))
except ValueError as error:
    print('conversion error', error is marker, str(error), events)

class Result(str):
    pass
class Spec(str):
    def __str__(self):
        events.append('unexpected spec conversion')
        return 'wrong spec'

result = Result('ASCII')
formatted = Result('formatted')
spec = Spec('>9')
class Carrier:
    def __str__(self):
        events.append('carrier str')
        return result

    def __repr__(self):
        events.append('carrier repr')
        return result

    def __format__(self, format_spec):
        events.append(('carrier format', type(format_spec).__name__, format_spec is spec))
        return result

class SpecFactory:
    def __format__(self, ignored):
        events.append('spec factory')
        return spec

carrier = Carrier()
def show(label, value):
    print(label, type(value).__name__, str.__str__(value), value is result, value is formatted, events)
    events.clear()

events.clear()
show('result str', str(carrier))
show('result repr', repr(carrier))
show('result ascii', ascii(carrier))
show('result format', format(carrier, ''))
show('result spec identity', format(carrier, spec))
show('single result field', f'{carrier}')
show('multiple result fields', f'{carrier}{""}')
show('prefixed result field', f'prefix:{carrier}')
show('nested spec identity', f'{carrier:{SpecFactory()}}')
show('converted result field', f'{carrier!s}')
show('repr result field', f'{carrier!r}')
show('ascii result field', f'{carrier!a}')

class ReprOnly:
    def __repr__(self):
        events.append('repr only')
        return result

repr_only = ReprOnly()
show('repr-only str', str(repr_only))
show('repr-only base str', object.__str__(repr_only))
show('repr-only format', format(repr_only, ''))
show('repr-only base format', object.__format__(repr_only, ''))
show('repr-only result field', f'{repr_only}')

class Wrapped(str):
    def __format__(self, format_spec):
        events.append(('returned format', str.__str__(format_spec)))
        return formatted

result = Wrapped('held')
show('converted custom format', f'{carrier!s}')
show('converted explicit spec', f'{carrier!s:}')
show('converted custom width', f'{carrier!s:>9}')
show('converted custom nested', f'{carrier!r:{SpecFactory()}}')
show('converted custom prefixed', f'prefix:{carrier!s}')

class Trap(str):
    def __str__(self):
        events.append('unexpected result conversion')
        return 'wrong result'

result = Trap('raw payload')
show('single raw field', f'{carrier}')
show('multiple raw fields', f'{carrier}{""}')
show('prefixed raw field', f'prefix:{carrier}')
result = Result('é')
show('escaped result ascii', ascii(carrier))
show('escaped result field', f'{carrier!a}')
