import sys
import generic_support as support
sys.modules['typing'] = support
events = support.events
class Base:
    pass
def decorator():
    events.append('decorator')
    def apply(cls):
        events.append('apply')
        return cls
    return apply
def base():
    events.append('base')
    frame = sys._getframe(1)
    print(frame.f_code.co_name, frame.f_code.co_qualname)
    print(frame.f_locals['T'] is support.parameters[-1][0], '.generic_base' in frame.f_locals)
    return Base
@decorator()
class C[T: missing, U:(int,str)](base()):
    'generic class doc'
    seen = __type_params__
    def method(self):
        return T
    print(T is __type_params__[0])
print(events)
print(C.__name__, C.__qualname__, C.__doc__)
print(C.seen is C.__type_params__, support.parameters[-1] is C.__type_params__)
print(C.__bases__ == (Base, support.ExplicitUserBase))
print(C.method.__code__.co_freevars, C().method() is C.__type_params__[0])
t = C.__type_params__[0]
u = C.__type_params__[1]
print(type(t).__name__, type(t).__module__, t.__name__, t.__module__, t.__infer_variance__)
missing = int
print(t.__bound__ is int, u.__constraints__ == (int,str))
print(t.evaluate_bound.__name__, t.evaluate_bound.__qualname__, t.evaluate_bound.__code__.co_varnames, t.evaluate_bound.__defaults__)
try:
    t.evaluate_bound(3)
except NotImplementedError as error:
    print(type(error).__name__, str(error))
def outer(value):
    class Inner[T: value]:
        def method(self):
            return T,value
    return Inner
Inner = outer(str)
print(Inner.__qualname__, Inner.__type_params__[0].evaluate_bound.__qualname__)
print(Inner.__type_params__[0].__bound__ is str, Inner.method.__code__.co_freevars)
print(Inner().method() == (Inner.__type_params__[0],str))
class Outer:
    token = int
    class Inner[V: token]:
        def method(self):
            return V
print(Outer.Inner.__qualname__, Outer.Inner.__type_params__[0].__bound__ is int)
print(Outer.Inner.__type_params__[0].evaluate_bound.__code__.co_freevars)
class Private[__T]:
    value = __T
    def method(self):
        return __T
print(Private.value.__name__, Private.method.__code__.co_freevars, Private().method() is Private.__type_params__[0])
