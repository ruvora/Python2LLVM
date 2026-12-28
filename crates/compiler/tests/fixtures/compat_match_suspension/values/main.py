events = []
class Point:
    __match_args__ = ('x','y')
    def __init__(self,x,y): self.x=x; self.y=y
class Constants:
    TWO = 2

def subject(value):
    events.append('subject')
    return value

def classify(value):
    match subject(value):
        case None:
            yield 'none'
        case True:
            yield 'true'
        case Constants.TWO | 3 as number:
            reply = yield ('number',number)
            yield ('reply',reply,number)
        case Point(x,y) if x < 0:
            yield ('negative',x,y)
        case Point(x,_) as whole:
            yield ('point',x,whole.y)
        case other:
            yield ('other',type(other).__name__)
    yield 'after'

for value in [None,True,2,3,Point(-1,4),Point(5,6),'text']:
    events.clear()
    g=classify(value)
    first=next(g)
    print(first,g.send('sent'),list(g),events)

def loops():
    for item in [1,2,3,4]:
        match item:
            case 1:
                yield 'continue'
                continue
            case 2:
                yield from ['two-a','two-b']
            case 3:
                yield 'break'
                break
            case _:
                yield 'unexpected'
    else:
        yield 'unexpected else'
    yield 'loop done'
print(list(loops()))

payload = ['return alias']
def child():
    yield 'child'
    return payload

def pending():
    try:
        match 1:
            case 1:
                value = yield from child()
                return value
    finally:
        yield 'cleanup'
g=pending()
print(next(g),next(g))
try:
    next(g)
except StopIteration as error:
    print(error.value is payload)

# This is the original dataclasses._get_slots algorithm. Explicit protocol
# inputs exercise its branches; native __slots__ class layout is a separate gate.
def _get_slots(cls):
    match cls.__dict__.get('__slots__'):
        case None:
            slots = []
            if getattr(cls,'__weakrefoffset__',-1) != 0:
                slots.append('__weakref__')
            if getattr(cls,'__dictoffset__',-1) != 0:
                slots.append('__dict__')
            yield from slots
        case str(slot):
            yield slot
        case iterable if not hasattr(iterable,'__next__'):
            yield from iterable
        case _:
            raise TypeError(f"Slots of '{cls.__name__}' cannot be determined")
class SlotProtocol:
    def __init__(self,value):
        self.__slots__=value
        self.__name__='ProtocolInput'
class IteratorProtocol:
    def __iter__(self): return self
    def __next__(self): raise StopIteration
for value in [None,'single',['left','right'],IteratorProtocol()]:
    source=SlotProtocol(value)
    try:
        print('slots',list(_get_slots(source)))
    except TypeError as error:
        print(type(error).__name__,str(error))
