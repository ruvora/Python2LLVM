events=[]
def cleaned(value):
    if ' object at 0x' in value:
        return value.split(' object at 0x')[0]+' object at ADDRESS>'
    return value
for name in ['__repr__','__str__','__format__']:
    method=object.__dict__[name]
    print(name,type(method).__name__,method.__objclass__ is object,method.__qualname__,getattr(object,name) is method)
print(type(type.__dict__['__repr__']).__name__,type.__repr__ is type.__dict__['__repr__'])
class C:pass
value=C()
first=object.__repr__(value)
print(first==object.__repr__(value),cleaned(first))
for module in ['builtins','custom',None,17]:
    C.__module__=module
    print(cleaned(object.__repr__(value)))
C.__module__='__main__'
C.__qualname__='Outer.Renamed'
print(cleaned(object.__repr__(value)),repr(C),type.__repr__(C))
class Meta(type):
    def __getattribute__(cls,name):
        events.append(name)
        return super().__getattribute__(name)
class WithMeta(metaclass=Meta):pass
obj=WithMeta()
events.clear()
print(cleaned(object.__repr__(obj)),events)
class Custom:
    def __repr__(self):
        events.append('repr')
        return 'custom-repr'
    def __str__(self):
        events.append('str')
        return 'custom-str'
custom=Custom()
events.clear()
print(cleaned(object.__repr__(custom)),events)
print(object.__str__(custom),events)
print(object.__format__(custom,''),events)
print(repr([1,2]),repr({'x':3}),repr((4,5)))
for error in [TypeError(),TypeError('message'),TypeError('a','b'),KeyError('x'),OSError(2,'bad','x')]:
    print(str(error),BaseException.__str__(error),repr(error),BaseException.__repr__(error))
group=ExceptionGroup('group',[ValueError('v')])
print(str(group),BaseException.__str__(group))
