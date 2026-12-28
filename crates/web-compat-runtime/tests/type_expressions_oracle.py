"""CPython 3.14 developer oracle for native GenericAlias/Union values."""
import types,typing,json,sys
def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    out={}
    origins=[list,dict,tuple,set,frozenset,type]
    out['subscriptions']=[[repr(origin[int]),type(origin[int]).__name__,origin[int].__origin__ is origin,origin[int].__args__==(int,),origin[int].__parameters__==()] for origin in origins]
    out['constructor']=[[repr(types.GenericAlias(origin,(int,))),types.GenericAlias(origin,(int,)).__origin__ is origin] for origin in [None,1,(),int]]
    out['empty_and_lists']=[repr(types.GenericAlias(list,())),repr(types.GenericAlias(dict,(str,int))),repr(types.GenericAlias(list,[int,str])),repr(types.GenericAlias(list,'X'))]
    a=list[int];b=list[int];star=next(iter(a))
    out['alias_equality']=[a==b,a is b,a==dict[int],a==star,a==1,a.__parameters__ is a.__parameters__]
    it=iter(tuple[int,...]);star=next(it)
    try:next(it)
    except StopIteration:ended=True
    out['iterator']=[type(it).__name__,repr(star),star.__unpacked__,star.__origin__ is tuple,star.__args__==(int,...),star.__typing_unpacked_tuple_args__==(int,...),ended]
    out['descriptor']=[type(vars(list)['__class_getitem__']).__name__,list.__class_getitem__.__self__ is list,list.__class_getitem__.__module__,list.__class_getitem__.__objclass__ if hasattr(list.__class_getitem__,'__objclass__') else None,'__class_getitem__' in vars(type)]
    out['call']=[list[int]()==[],dict[str,int]()=={},tuple[int]()==(),set[int]()==set(),frozenset[int]()==frozenset()]
    out['union']=[repr(int|str),repr(str|int),(int|str)==(str|int),(int|int) is int,repr(int|None),repr(None|int),repr((int|str)|int),type(int|str).__name__,type(int|str).__module__,(int|str).__origin__ is typing.Union,types.UnionType is typing.Union]
    out['union_args']=[(int|str).__args__==(int,str),(str|int).__args__==(str,int),(int|str).__parameters__==(),repr(types.UnionType['X',int]),repr(types.UnionType[1,2]),types.UnionType[int] is int]
    out['runtime_checks']=[isinstance(1,int|str),isinstance('x',int|str),isinstance([],int|str),isinstance(1,int|list[int])]
    out['errors']={}
    for name,fn in [('ga_zero',lambda:types.GenericAlias()),('ga_one',lambda:types.GenericAlias(list)),('ga_keyword',lambda:types.GenericAlias(origin=list,args=int)),('ga_index',lambda:list[int][str]),('union_index',lambda:(int|str)[str]),('union_empty',lambda:types.UnionType[()]),('union_call',lambda:types.UnionType()),('isinstance_parameterized',lambda:isinstance([],list[int])),('isinstance_union_error',lambda:isinstance([],int|list[int])),('str_subscript',lambda:str[int])]:
        try:fn()
        except Exception as e:out['errors'][name]=[type(e).__name__,str(e)]
    out['readonly']={}
    for label,value in [('alias',list[int]),('union',int|str)]:
        for name in ['__args__','__parameters__','foo']:
            try:setattr(value,name,1)
            except Exception as error:out['readonly'][label+name]=[str(error),error.name,error.obj is value]
    class C:
        def __init__(self):pass
    alias=types.GenericAlias(C,int);instance=alias();out['orig_class']=[type(instance) is C,instance.__orig_class__ is alias]
    class Parameter:
        def __typing_subst__(self,value):return value
    p=Parameter()
    class Nested:__parameters__=(p,)
    # Bare classes deliberately ignore __parameters__; instances expose it.
    alias=types.GenericAlias(list,([Nested(),p,p],Nested))
    out['parameters']=[alias.__parameters__==(p,),alias.__parameters__[0] is p,alias.__parameters__ is alias.__parameters__]
    return out
if __name__=='__main__':
    text=json.dumps(observations(),indent=2)+'\n'
    if len(sys.argv)>1:
        from pathlib import Path
        Path(sys.argv[1]).write_text(text,encoding='utf-8')
    else:print(text,end='')
