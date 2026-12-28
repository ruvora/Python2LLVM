def shape(e):
    if e is None: return None
    if isinstance(e, BaseExceptionGroup):
        return (type(e).__name__,e.message,[shape(x) for x in e.exceptions])
    return (type(e).__name__,str(e))
def record(name,f):
    try:
        value=f()
        if isinstance(value,BaseException): value=shape(value)
        print(name,value)
    except BaseException as e: print(name,type(e).__name__,str(e))
a=ValueError('a');b=TypeError('b');c=GeneratorExit('c')
for cls in (BaseExceptionGroup,ExceptionGroup):
    record(cls.__name__+' good',lambda:cls('m',[a,b]))
    record(cls.__name__+' base',lambda:cls('m',[a,c]))
    record(cls.__name__+' empty',lambda:cls('m',[]))
    record(cls.__name__+' invalid',lambda:cls('m',[3]))
    record(cls.__name__+' generator',lambda:cls('m',(x for x in [a,b])))
g=BaseExceptionGroup('root',[a,BaseExceptionGroup('nested',[b,c])])
print('mro',issubclass(ExceptionGroup,Exception),ExceptionGroup.__bases__==(BaseExceptionGroup,Exception))
print('members',type(BaseExceptionGroup.message).__name__,type(BaseExceptionGroup.exceptions).__name__,BaseExceptionGroup.message.__objclass__ is BaseExceptionGroup)
print('stable',g.exceptions is g.exceptions)
print('split',tuple(shape(x) for x in g.split(ValueError)))
print('subgroup',shape(g.subgroup(Exception)),g.subgroup(BaseException) is g)
events=[]
def condition(e):
    events.append(type(e).__name__)
    return isinstance(e,ValueError)
print('predicate',shape(g.subgroup(condition)),events)
class Derived(BaseExceptionGroup):
    def derive(self,excs):
        events.append('derive')
        return Derived(self.message,excs)
events=[];d=Derived('derived',[a,b]);parts=d.split(ValueError)
print('derive',tuple(shape(x) for x in parts),events)
class Default(BaseExceptionGroup): pass
print('default',shape(Default('d',[a,b]).derive([a])))
try:g.message='bad'
except AttributeError as e: print('readonly message',str(e))
try:g.exceptions=()
except AttributeError as e: print('readonly exceptions',str(e))
source=[a];x=ExceptionGroup('frozen',source);source.append(b)
print('frozen',x.args[1] is source,shape(x),repr(x));x.args=();print('args',repr(x),str(x))
x=ExceptionGroup('meta',[a,b]);x.__notes__=['note'];left,right=x.split(ValueError)
print('metadata',x.__suppress_context__,left.__suppress_context__,left.__notes__,left.__notes__ is right.__notes__)
