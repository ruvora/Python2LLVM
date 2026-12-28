def f(self, value=7):
    "original function doc"
    return self, value

function = type(f)
slot = function.__dict__['__get__']
print(type(slot).__name__, slot is function.__get__)
print(slot.__name__, slot.__qualname__, slot.__objclass__ is function)
print(slot.__doc__)
wrapper = f.__get__
print(type(wrapper).__name__, wrapper.__self__ is f, wrapper.__objclass__ is function)
print(wrapper.__name__, wrapper.__qualname__, wrapper.__doc__ == slot.__doc__)
print(f.__get__(None, function) is f, f.__get__(None, 17) is f)
print(slot(f, None, 17) is f)
receiver = ['receiver']
bound = wrapper(receiver)
print(type(bound).__name__, bound.__self__ is receiver, bound.__func__ is f)
print(bound(), bound(9))
print(bound.__func__.__globals__ is f.__globals__)
print(bound.__func__.__defaults__ is f.__defaults__)
print(bound.__name__, bound.__qualname__, bound.__doc__)
f.__defaults__ = (21,)
print(bound())
print(f.__get__(False, 17)(11), f.__get__(17)(13))
print(hasattr(print, '__get__'), hasattr(len, '__get__'))

class C:
    action = f

obj = C()
print(C.action is f, obj.action.__self__ is obj, obj.action.__func__ is f)
f.__dict__['__get__'] = 42
print(f.__get__, obj.action.__func__ is f)
del f.__dict__['__get__']
print(type(f.__get__).__name__)

def maker():
    value = [1]
    def nested(receiver, item=3):
        return receiver, value, item
    return nested, value

nested, value = maker()
method = nested.__get__('bound', None)
value.append(5)
print(method())
print(method.__func__ is nested)
print(method.__func__.__closure__ is nested.__closure__)
print(method.__func__.__closure__[0].cell_contents is value)

# Original enum's descriptor predicate must recognize ordinary source functions.
def _is_descriptor(obj):
    return (
        hasattr(obj, '__get__') or
        hasattr(obj, '__set__') or
        hasattr(obj, '__delete__')
        )

print(_is_descriptor(f), _is_descriptor(nested), _is_descriptor(print))

# Same descriptor filtering mechanism as enum.EnumDict during Flag construction.
class MethodNamespace(dict):
    def __setitem__(self, name, value):
        if name == '_get_value' and not _is_descriptor(value):
            dict.__setitem__(self, 'unexpected_member', name)
        dict.__setitem__(self, name, value)

class Meta(type):
    @classmethod
    def __prepare__(metacls, name, bases):
        return MethodNamespace()

class Flags(metaclass=Meta):
    def _get_value(self):
        return 7

print('unexpected_member' in Flags.__dict__)
print(_is_descriptor(Flags.__dict__['_get_value']), Flags()._get_value())
