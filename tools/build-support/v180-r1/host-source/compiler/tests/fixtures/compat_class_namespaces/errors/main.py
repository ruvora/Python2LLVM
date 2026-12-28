events = []
mode = ''
marker = ValueError('original')

class Namespace(dict):
    def __getitem__(self, key):
        if key == 'missing':
            events.append(('get', key))
            if mode == 'load-index':
                raise IndexError('load')
            if mode == 'load-value':
                raise marker
            raise KeyError('load')
        return dict.__getitem__(self, key)
    def __setitem__(self, key, value):
        if key == 'watched':
            events.append(('set', key, value))
            dict.__setitem__(self, 'partial', value)
            if mode == 'store':
                raise marker
        return dict.__setitem__(self, key, value)
    def __delitem__(self, key):
        if key == 'watched':
            events.append(('del', key))
            if mode == 'delete-key':
                raise KeyError('delete')
            if mode == 'delete-index':
                raise IndexError('delete')
            if mode == 'delete-value':
                raise marker
        return dict.__delitem__(self, key)

class Meta(type):
    last = None
    @classmethod
    def __prepare__(mcls, name, bases):
        result = Namespace()
        mcls.last = result
        return result

def show(error):
    print(type(error).__name__, str(error), getattr(error, 'name', None), error is marker)
    print(None if error.__context__ is None else type(error.__context__).__name__)

def loads():
    try:
        class C(metaclass=Meta):
            watched = missing
    except BaseException as caught:
        show(caught)
    print(events)
    events.clear()

for mode in ('load-key', 'load-index', 'load-value'):
    loads()
mode = 'store'
try:
    class C(metaclass=Meta):
        watched = 9
except ValueError as caught:
    show(caught)
print(Meta.last['partial'], 'watched' in Meta.last, events)
events.clear()
for mode in ('delete-key', 'delete-index', 'delete-value', 'delete-missing'):
    try:
        class C(metaclass=Meta):
            if mode != 'delete-missing':
                watched = 7
            del watched
    except BaseException as caught:
        show(caught)
    print(events)
    events.clear()
