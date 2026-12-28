token = 'global'
import sys
class Meta(type):
    @classmethod
    def __prepare__(meta, name, bases):
        return {'token': 'prepared'}

def outer():
    token = 'outer'
    class Plain:
        frame = sys._getframe()
        print('plain', token)
        def read(self):
            return token
    class Local:
        print('local before', token)
        token = 'class'
        def read(self):
            return token
    class Global:
        global token
        print('global', token)
        def read(self):
            return token
    class Prepared(metaclass=Meta):
        nonlocal token
        print('prepared before', token)
        token = 'written'
        print('prepared after', token)
        def read(self):
            return token
    print(Plain().read(), Local().read(), Global().read(), Prepared().read(), token)
    print(Plain.__qualname__, Prepared.read.__qualname__)
    print(Prepared.read.__code__.co_freevars, Prepared.read.__code__.co_flags & 16)
    print(Plain.frame.f_code.co_freevars, Plain.frame.f_code.co_cellvars)
    return Plain

C = outer()
print(C().read())

def factory(compare):
    class K:
        def __init__(self, obj):
            self.obj = obj
        def __lt__(self, other):
            return compare(self.obj, other.obj) < 0
    return K

def compare(a, b):
    return a - b
K = factory(compare)
print(K(2) < K(5), K(5) < K(2), K.__lt__.__closure__[0].cell_contents is compare)

class Empty:
    frame = sys._getframe()
print(Empty.frame.f_code.co_cellvars)
