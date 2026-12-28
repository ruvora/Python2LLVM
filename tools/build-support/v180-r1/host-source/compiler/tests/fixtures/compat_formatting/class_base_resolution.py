from types import GenericAlias
events = []
class Meta(type):
    @classmethod
    def __prepare__(meta, name, bases):
        events.append(('prepare', name, tuple(base.__name__ for base in bases)))
        return {}
    def __new__(meta, name, bases, namespace):
        events.append(('new', name, '__orig_bases__' in namespace))
        return super().__new__(meta, name, bases, namespace)
class Base(metaclass=Meta):
    pass
class Other:
    pass
class Alias:
    def __mro_entries__(self, bases):
        events.append(('entries', bases == (self, Other)))
        return (Base,)
alias = Alias()
events.clear()
class Child(alias, Other):
    events.append(('body', '__orig_bases__' in locals()))
    __orig_bases__ = 'overwritten by class machinery'
print(events)
print(Child.__bases__ == (Base, Other), Child.__orig_bases__ == (alias, Other))
native_alias = GenericAlias(Base, int)
events.clear()
class NativeChild(native_alias):
    pass
print(events, NativeChild.__bases__ == (Base,), NativeChild.__orig_bases__ == (native_alias,))
class Removes:
    def __mro_entries__(self, bases):
        return ()
empty = Removes()
class Removed(empty):
    pass
print(Removed.__bases__ == (object,), Removed.__orig_bases__ == (empty,))
class Bad:
    def __mro_entries__(self, bases):
        return []
try:
    class Invalid(Bad()):
        raise AssertionError('body must not run')
except TypeError as error:
    print(str(error))
failure = KeyError('base failure')
class Broken:
    def __mro_entries__(self, bases):
        raise failure
try:
    class Invalid(Broken()):
        pass
except KeyError as error:
    print('same', error is failure)
