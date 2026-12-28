# Watches executable class namespace operations, not unrelated metadata fields.
events = []
outside = 30
exported = 0

class Namespace(dict):
    def __getitem__(self, key):
        if key in ('__name__', 'value', 'outside', 'missing', 'outer'):
            events.append(('get', key))
        if key == '__name__':
            return 'prepared.module'
        if key == 'outer':
            return 'namespace outer'
        return dict.__getitem__(self, key)
    def __missing__(self, key):
        if key == 'missing':
            return 60
        raise KeyError(key)
    def __setitem__(self, key, value):
        if key in ('__module__', '__qualname__', 'value', 'copied', 'exported'):
            events.append(('set', key, value))
        if key == 'value' and isinstance(value, int):
            value = value + 1
        return dict.__setitem__(self, key, value)
    def __delitem__(self, key):
        if key == 'value':
            events.append(('del', key))
        return dict.__delitem__(self, key)

class Meta(type):
    @classmethod
    def __prepare__(mcls, name, bases):
        return Namespace()

class Example(metaclass=Meta):
    value = 10
    copied = value
    global_value = outside
    missing_value = missing
    del value
    global exported
    exported = 41

print(Example.__module__, Example.copied, Example.global_value, Example.missing_value)
print(hasattr(Example, 'value'), exported)
print(events)
events.clear()

def enclosing():
    outer = 17
    class Nested(metaclass=Meta):
        value = outer
        def method(self):
            return outer
    return Nested

Nested = enclosing()
print(Nested.value, Nested().method(), Nested.__module__)
print(events)

events.clear()
class RealBase:
    pass
class Replaced:
    def __mro_entries__(self, bases):
        return (RealBase,)
replacement = Replaced()
class Resolved(replacement, metaclass=Meta):
    marker = 'body'
print(Resolved.__orig_bases__[0] is replacement, Resolved.__bases__ == (RealBase,))
print(events)
