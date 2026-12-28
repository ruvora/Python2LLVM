import sys
def factory():
    captured = int
    def target(x: captured):
        return x
    def change(value):
        nonlocal captured
        captured = value
    return target, change
target, change = factory()
print(target.__closure__ is None, target.__annotate__.__code__.co_freevars, factory.__code__.co_cellvars)
change(str)
print(target.__annotations__['x'] is str)
change(int)
print(target.__annotations__['x'] is str, target.__annotate__(1)['x'] is int)
def snapshot():
    return sys._getframe(1).f_locals['format']
def collision():
    format = bool
    def target(x: (format, snapshot(), lambda: format)):
        return x
    return target
target = collision()
values = target.__annotations__['x']
print(values[0] is bool, values[1], values[2]() is bool)
print(target.__closure__ is None, target.__annotate__.__code__.co_varnames, target.__annotate__.__code__.co_freevars)
