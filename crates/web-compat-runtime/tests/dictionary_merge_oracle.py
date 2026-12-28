"""Developer-only CPython 3.14 dictionary-unpacking oracle."""
import json
import sys
from types import MappingProxyType

def observations():
    assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
    log = []
    out = {}
    class Mapping:
        def __init__(self, keys, mode='', error=None): self.key_list,self.mode,self.error=keys,mode,error
        def keys(self):
            log.append('keys')
            if self.mode == 'keys': raise self.error
            return self.key_list
        def __getitem__(self,key):
            log.append('get:'+str(key))
            if self.mode == 'getitem': raise self.error
            if key == 'a':
                if self.mode == 'replace': self.key_list[1]='c'
                if self.mode == 'append': self.key_list.append('c')
                if self.mode == 'remove': self.key_list.pop()
            return str(key)+'!'
    Mapping.__name__=Mapping.__qualname__='Mapping'
    class BadKeys: keys=42
    class StarIterator:
        def __init__(self): self.index=0
        def __iter__(self): log.append('iterator.iter');return self
        def __length_hint__(self): log.append('iterator.hint');return 2
        def __next__(self):
            if self.index==2: log.append('stop');raise StopIteration
            log.append('next:'+str(self.index));self.index+=1;return self.index
    class Star:
        def __iter__(self):log.append('star.iter');return StarIterator()
        def __len__(self):log.append('star.len');return 2
    cases={'dict_overwrite':{'before':7,'x':1},'nonstr':{1:2},'proxy':MappingProxyType({'x':3}),
           'mapping':Mapping(['b','a']),'repeated':Mapping(['a','a']),
           'live_replace':Mapping(['a','b'],'replace'),'live_append':Mapping(['a','b'],'append'),
           'live_remove':Mapping(['a','b'],'remove'),'keys_collect':Mapping(Star()),
           'primitive_int':42,'primitive_none':None,'bad_keys_attribute':BadKeys(),'bad_keys_result':Mapping(42)}
    for where in ['keys','getitem']:
        for cls in [AttributeError,KeyError,ValueError]: cases[where+'_'+cls.__name__]=Mapping(['x'],where,cls('body'))
    for name,source in cases.items():
        log.clear()
        try: out[name]={'result':[list(pair) for pair in {'before':0,**source}.items()],'trace':list(log)}
        except Exception as error:out[name]={'error':[type(error).__name__,str(error)],'trace':list(log)}
    return out

if __name__=='__main__':print(json.dumps(observations(),ensure_ascii=False,indent=2))
