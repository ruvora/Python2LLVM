from _abc import _abc_init, _abc_register, _abc_subclasscheck, _abc_instancecheck, get_cache_token, _reset_registry, _reset_caches, _get_dump
import _abc
import sys
print('provider', _abc.__spec__.origin, '_abc' in sys.builtin_module_names)

class Meta(type):
    def __new__(mcls, name, bases, namespace, **kwargs):
        cls = super().__new__(mcls, name, bases, namespace, **kwargs)
        _abc_init(cls)
        return cls
    def __subclasscheck__(cls, subject):
        return _abc_subclasscheck(cls, subject)
    def __instancecheck__(cls, instance):
        return _abc_instancecheck(cls, instance)

def abstract(function):
    function.__isabstractmethod__ = True
    return function

class Base(metaclass=Meta):
    @abstract
    def required(self):
        return 1

print(type(Base._abc_impl).__name__, len(Base.__abstractmethods__), 'required' in Base.__abstractmethods__)
try:
    Base()
except TypeError as error:
    print(type(error).__name__, str(error))

class Concrete(Base):
    def required(self):
        return 42
print(Concrete().required(), isinstance(Concrete(), Base), issubclass(Concrete, Base))

class Other:
    pass
class Child(Other):
    pass
before = get_cache_token()
print('negative', issubclass(Other, Base), isinstance(Other(), Base))
print('register', _abc_register(Base, Other) is Other, get_cache_token() == before + 1)
print('virtual', issubclass(Other, Base), issubclass(Child, Base), isinstance(Child(), Base), Base not in Other.__mro__)
before = get_cache_token()
_abc_register(Base, Other)
print('noop', get_cache_token() == before)
dump = _get_dump(Base)
print('dump', len(dump), len(dump[0]), len(dump[1]), len(dump[2]), dump[3] == get_cache_token())
for reference in dump[0]:
    callback = reference.__callback__
    plain = type(reference)(Other)
    print('weak-reference', type(reference).__name__, reference() is Other, callback is None, reference is plain, reference == plain, plain in dump[0])
    print('callback-metadata', type(callback).__name__, callback.__name__, callback.__qualname__, callback.__module__, type(callback.__self__).__name__, type(callback.__self__()).__name__)
    print('callback-call', callback(42) is None, len(_get_dump(Base)[0]))
    print('callback-remove', callback(plain) is None, len(_get_dump(Base)[0]), issubclass(Other, Base))
_reset_registry(Base)
print('positive-cache', issubclass(Other, Base), issubclass(Child, Base))
_reset_caches(Base)
print('cleared', issubclass(Other, Base), issubclass(Child, Base))
try:
    _abc_register(Base, object)
except RuntimeError as error:
    print('cycle', str(error))

class Alternative(Base):
    def __new__(cls):
        return object()
print('custom-new', type(Alternative()) is object)

class Wrapper(metaclass=Meta):
    @classmethod
    @abstract
    def method(cls):
        pass
    @staticmethod
    @abstract
    def static():
        pass
    @property
    @abstract
    def prop(self):
        pass
print('descriptors', len(Wrapper.__abstractmethods__), 'method' in Wrapper.__abstractmethods__, 'static' in Wrapper.__abstractmethods__, 'prop' in Wrapper.__abstractmethods__)

class StrictHook(metaclass=Meta):
    @classmethod
    def __subclasshook__(cls, subject):
        return 1
try:
    issubclass(Other, StrictHook)
except AssertionError as error:
    print('strict-hook', str(error))
try:
    _abc_register(Base, 1)
except TypeError as error:
    print('register-type', str(error))
