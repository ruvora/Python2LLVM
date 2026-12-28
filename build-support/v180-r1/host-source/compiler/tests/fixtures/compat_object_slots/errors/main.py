events=[]
class Bad:
    def __repr__(self):
        events.append('repr')
        return 17
    def __str__(self):
        events.append('str')
        return 23
value=Bad()
print(object.__str__(value),events)
for name in ['repr','str','format-empty','format-nonempty','format-nonstr','repr-missing','repr-extra','str-keyword','format-missing']:
    events.clear()
    try:
        if name=='repr':repr(value)
        elif name=='str':str(value)
        elif name=='format-empty':object.__format__(value,'')
        elif name=='format-nonempty':object.__format__(value,'x')
        elif name=='format-nonstr':object.__format__(value,1)
        elif name=='repr-missing':object.__repr__()
        elif name=='repr-extra':object.__repr__(value,1)
        elif name=='str-keyword':object.__str__(value,other=1)
        else:object.__format__(value)
    except TypeError as error:print(name,str(error),events)
class Empty:pass
empty=Empty()
try:getattr(None,'_boundary_')
except AttributeError as error:print(error.name,error.obj is None,str(error))
print(getattr(None,'_boundary_',empty) is empty,None.__class__ is type(None))
