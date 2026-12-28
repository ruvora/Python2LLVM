import sys
def factory(z, a):
    b = 1
    ordinary = 6
    def read():
        return z, a, b
    frame = sys._getframe()
    frame.f_locals['b'] = 9
    print(read(), frame.f_code is factory.__code__)
    print(frame.f_code.co_varnames, frame.f_code.co_cellvars, frame.f_code.co_freevars)
    print(frame.f_locals['b'], type(frame.f_locals).__name__, frame.f_locals is frame.f_locals)
    return read, frame
read, frame = factory(3, 4)
read.__closure__[1].cell_contents = 99
print(read(), frame.f_locals['b'])
print(read.__code__.co_varnames, read.__code__.co_freevars, read.__code__.co_flags)
read.__name__ = 'changed'
print(read.__name__, read.__code__.co_name, read.__code__.co_qualname)

def metadata_order():
    a = b
    for c in d:
        pass
    dictionary = {e: f, g: h}
    b = 1
    d = ()
    e = 2
    f = 3
    g = 4
    h = 5
print(metadata_order.__code__.co_varnames)
def definition_order():
    @decorator
    def made(x=default):
        return x
    decorator = 1
    default = 2
print(definition_order.__code__.co_varnames)
