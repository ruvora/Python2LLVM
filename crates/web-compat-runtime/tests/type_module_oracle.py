"""Independent CPython developer oracle for the implemented native types APIs."""
import types,json,sys
def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    names=['GenericAlias','UnionType','FunctionType','LambdaType','ClassMethodDescriptorType','ModuleType','CodeType','NoneType','AsyncGeneratorType','MappingProxyType','MethodWrapperType']
    out={'identities':{n:[getattr(types,n).__name__,getattr(types,n).__module__] for n in names},'aliases':[types.FunctionType is types.LambdaType,types.BuiltinFunctionType is types.BuiltinMethodType],'all':types.__all__}
    a=(int,);b=[int,1];out['unchanged']=[types.resolve_bases(a) is a,types.resolve_bases(b) is b]
    original=(list[int],int);out['resolved']=[x.__name__ for x in types.resolve_bases(original)]
    class Parent:pass
    Parent.__orig_bases__=original
    class Child(Parent):pass
    out['original_bases']=[types.get_original_bases(Parent) is original,types.get_original_bases(Child)==(Parent,)]
    events=[]
    class Proxy:
        @property
        def __mro_entries__(self):
            events.append('get')
            def callback(bases):
                events.append('call');bases[1]=str;return (list,)
            return callback
    base=[Proxy(),int]
    out['mutation']=[[x.__name__ for x in types.resolve_bases(base)],events,base[1] is str]
    return out
if __name__=='__main__':
    data=json.dumps(observations(),indent=2)+'\n'
    if len(sys.argv)>1:
        from pathlib import Path
        Path(sys.argv[1]).write_text(data,encoding='utf-8')
    else:print(data,end='')
