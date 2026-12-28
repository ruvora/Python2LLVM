import sys
events = []
mode = ''

def active():
    value = sys.exception()
    return None if value is None else str(value)

class Namespace(dict):
    def __setitem__(self, key, value):
        if key == 'error':
            events.append(('set', value is None, active()))
            if value is None:
                if mode == 'store-fails':
                    raise ValueError('clear store')
                if mode == 'ignore-none':
                    return
        return dict.__setitem__(self, key, value)
    def __delitem__(self, key):
        if key == 'error':
            events.append(('del', active()))
            if mode == 'delete-fails':
                raise ValueError('clear delete')
        return dict.__delitem__(self, key)

class Meta(type):
    @classmethod
    def __prepare__(mcls, name, bases):
        return Namespace()

def run():
    try:
        class C(metaclass=Meta):
            try:
                raise ValueError('original')
            except ValueError as error:
                del error
    except BaseException as caught:
        print(type(caught).__name__, str(caught))
        print(None if caught.__context__ is None else str(caught.__context__))
    else:
        print('ok')
    print(events)
    events.clear()

for mode in ('normal', 'store-fails', 'delete-fails', 'ignore-none'):
    run()

mode = 'normal'
try:
    raise RuntimeError('outer')
except RuntimeError:
    run()
print(sys.exception())

def exit_handler():
    class C(metaclass=Meta):
        try:
            raise ValueError('body')
        except ValueError as error:
            raise TypeError('handler')
try:
    exit_handler()
except TypeError as caught:
    print(str(caught), str(caught.__context__))
print(events)
