import sys

def decorate(cls):
    print('decorated', cls.__qualname__)
    return cls

def outer():
    value = 'outer'
    __class__ = 'outer class'
    __classdict__ = 'outer dict'
    @decorate
    class C:
        frame = sys._getframe()
        print('class body', __class__)
        value = 'class'
        before = lambda default=value: (default, value)
        def owner(self):
            return __class__
        def dictionary_name(self):
            return __classdict__
        def annotated(self, arg: value):
            return arg
        class D:
            def read(self):
                return value, __class__
    print(C.before(), C().owner() is C, C().dictionary_name()['value'])
    print(C().annotated.__func__.__annotations__['arg'])
    result = C.D().read()
    print(result[0], result[1] is C.D, C.D.read.__qualname__)
    print(C.owner.__closure__[0].cell_contents is C)
    print('class first', C.frame.f_code.co_firstlineno)
    return C

C = outer()
print(C().owner() is C, C.D().read()[0])

events = []
class Base:
    def __init_subclass__(cls, *, marker):
        events.append(marker)
        super().__init_subclass__()
    def __init__(self, value):
        self.value = value

def build():
    class Child(Base, marker='child'):
        def __new__(cls, value):
            return super().__new__(cls)
        def __init__(self, value):
            super().__init__(value + 1)
    return Child

Child = build()
print(Child(4).value, events)
