events = []
T = 'outside'
Bound = int
def mark(label):
    events.append(label)
    return T
def decorator():
    events.append('decorator')
    def apply(function):
        events.append('apply')
        return function
    return apply
@decorator()
def generic[T: Bound, *Ts, **P](value:T=mark('positional'), *, keyword=mark('keyword'))->T:
    return T,value,keyword
print(events)
print(generic.__name__, generic.__qualname__, generic.__module__)
print(generic.__defaults__, generic.__kwdefaults__)
print(generic()[0] is generic.__type_params__[0], generic()[1:])
print(generic.__code__.co_freevars, generic.__code__.co_firstlineno)
names = []
for parameter in generic.__type_params__:
    names.append((type(parameter).__name__,parameter.__name__,parameter.__module__))
print(names)
Bound = str
print(generic.__type_params__[0].__bound__ is str)
print(generic.__annotations__['value'] is generic.__type_params__[0], generic.__annotations__['return'] is generic.__type_params__[0])
print('__type_params__' in generic.__dict__)
generic.__dict__['__type_params__'] = 'public key'
print(type(generic.__type_params__).__name__, generic.__dict__['__type_params__'])
try:
    generic.__type_params__ = None
except TypeError as error:
    print(str(error))
try:
    del generic.__type_params__
except TypeError as error:
    print(str(error))
def ordinary():
    pass
print(ordinary.__type_params__)
ordinary.__type_params__ = (1,)
print(ordinary.__type_params__, ordinary.__dict__)
print('Ts' in globals(), 'P' in globals(), T)
