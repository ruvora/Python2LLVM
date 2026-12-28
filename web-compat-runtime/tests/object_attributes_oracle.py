"""Developer-only CPython 3.14 attribute-hook and storage oracle."""
import json
import sys

def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    log=[]
    class Owner:
        def __getattribute__(self,name):
            log.append('get:'+name)
            if name=='custom':return 7
            return object.__getattribute__(self,name)
        def __getattr__(self,name):log.append('fallback:'+name);return 'fallback'
        def __setattr__(self,name,value):log.append('set:'+name);object.__setattr__(self,name,value);return 42
        def __delattr__(self,name):log.append('del:'+name);object.__delattr__(self,name);return 42
        @property
        def missing(self):raise AttributeError('getter body')
        @property
        def broken(self):raise ValueError('getter body')
    owner=Owner();owner.value=3
    values=[owner.value,owner.custom,owner.absent,owner.missing]
    try:owner.broken
    except Exception as e:values.append([type(e).__name__,str(e)])
    values += [object.__getattribute__(owner,'value')]
    object.__setattr__(owner,'raw',8);object.__delattr__(owner,'raw');del owner.value
    direct=[]
    try:object.__getattribute__(owner,'missing')
    except AttributeError as e:direct=[e.name,e.obj is owner]
    result={'hooks':{'values':values,'trace':list(log),'direct_property_error':direct}}
    class Plain:pass
    p=Plain();p.x=1;d=p.__dict__;d['y']=2
    aliases=[p.x,p.y,p.__dict__ is d]
    p.__dict__={'z':3};aliases += [d=={'x':1,'y':2},p.z,p.__dict__ is d]
    old=p.__dict__;del p.__dict__;aliases += [old=={'z':3},p.__dict__=={},p.__dict__ is old]
    e=AttributeError('body');e.x=1;ed=e.__dict__;ed['y']=2;ed['name']='raw';e.name='slot'
    aliases += [e.y,e.__dict__ is ed,e.name,ed['name']]
    try:del e.__dict__
    except Exception as error:aliases += [[type(error).__name__,str(error)]]
    result['storage']=aliases
    class Meta(type):
        def __getattribute__(self,name):
            log.append('meta_get:'+name)
            if name=='custom':return 11
            return type.__getattribute__(self,name)
        def __getattr__(self,name):log.append('meta_fallback:'+name);return 'meta fallback'
        def __setattr__(self,name,value):log.append('meta_set:'+name);return type.__setattr__(self,name,value)
        def __delattr__(self,name):log.append('meta_del:'+name);return type.__delattr__(self,name)
    class C(metaclass=Meta):pass
    log.clear();C.x=2;meta=[C.x,C.custom,C.absent,type.__getattribute__(C,'x')];del C.x
    result['metaclass']={'values':meta,'trace':list(log)}
    result['slots']=[type(object.__getattribute__).__name__,type(p.__getattribute__).__name__,object.__getattribute__ is object.__dict__['__getattribute__'],p.__getattribute__.__self__ is p]
    return result
if __name__=='__main__':print(json.dumps(observations(),ensure_ascii=False,indent=2))
