class Base: pass
class Child(Base): pass
for subject, target in [(Child, Base), (Base, Child), (bool, int), (int, (str, (int, 42))), (int, (str,)), (int, int | str), (1, ())]:
    print(issubclass(subject, target))
events = []
class Meta(type):
    def __subclasscheck__(cls, subject):
        events.append(subject is cls)
        return True
class Custom(metaclass=Meta): pass
print(issubclass(Custom, Custom), issubclass(42, Custom), events)
class FalseMeta(type):
    def __subclasscheck__(cls, subject):
        return False
class Reject(metaclass=FalseMeta): pass
print(issubclass(Reject, Reject))
problem = KeyError('same')
class BrokenMeta(type):
    def __subclasscheck__(cls, subject):
        raise problem
class Broken(metaclass=BrokenMeta): pass
try:
    issubclass(int, Broken)
except KeyError as error:
    print('same error', error is problem)
for args, keywords in [((), {}), ((int,), {}), ((int, str, object), {}), ((), {'cls': int}), ((1, int), {}), ((1, 42), {}), ((int, (str, 42)), {}), ((int, list[int]), {})]:
    try:
        issubclass(*args, **keywords)
    except TypeError as error:
        print(str(error))

alias = list[str]
print('alias bases', hasattr(alias, '__bases__'), alias.__origin__ is list)
try:
    issubclass(alias, Base)
except TypeError as error:
    print(str(error))

class Alias(type(alias)):
    __bases__ = (Base,)

print('alias subtype', issubclass(Alias(list, str), Base))

class ClassProxy:
    def __init__(self, bases):
        self.__bases__ = bases

parent = ClassProxy((object,))
child = ClassProxy((parent, Child))
unrelated = ClassProxy((object,))
print('class proxies', issubclass(child, parent), issubclass(child, Base), issubclass(child, unrelated))
