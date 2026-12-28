import sys
x = 'global'
__class__ = 'global class'
__classdict__ = 'global dict'
__conditional_annotations__ = 'global conditional'

def outer():
    x = 'outer'
    __class__ = 'outer class'
    __classdict__ = 'outer dict'
    __conditional_annotations__ = 'outer conditional'
    class C:
        global x
        print('body', x)
        values = [x for i in (1,)]
        snapshots = [locals() for i in (1,)]
        reserved = [(__class__, __classdict__, __conditional_annotations__) for i in (1,)]
        def owner(self):
            return __class__
    snapshot = C.snapshots[0]
    print(C.values, C.reserved)
    print(snapshot['i'], snapshot['x'], type(snapshot['__classdict__']) is dict, '__class__' in snapshot)
    return C

C = outer()
print(C().owner() is C)

def declaration_after_comprehension():
    result = [x for i in (1,)]
    global x
    return result
print(declaration_after_comprehension())
