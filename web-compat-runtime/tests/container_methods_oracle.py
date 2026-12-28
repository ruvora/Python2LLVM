"""Independent developer-only CPython 3.14 container-method oracle."""
import json
import sys

def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    out={}
    def tag(v):
        if type(v) is list:return {'list':[tag(x) for x in v]}
        if type(v) is tuple:return {'tuple':[tag(x) for x in v]}
        if type(v) is dict:return {'dict':[[tag(k),tag(x)] for k,x in v.items()]}
        return v
    def observe(name,code):
        try:out[name]={'result':tag(code())}
        except Exception as e:out[name]={'error':[type(e).__name__,str(e)]}
    def list_ops():
        a=[1,2];r=[]
        r += [a.append(3),a.copy()]
        r += [a.extend(a),a.copy()]
        r += [a.insert(-100,0),a.copy()]
        r += [a.pop(),a.pop(-2),a.copy()]
        r += [a.remove(1),a.copy()]
        r += [a.reverse(),a.copy()]
        r += [a.count(2),a.index(2),a.index(2,-3,100)]
        r += [a.clear(),a]
        return r
    observe('list_ops',list_ops)
    def dict_ops():
        d={'a':None};r=[d.get('a',9),d.get('x'),d.get('x',9)]
        r += [d.setdefault('a',9),d.setdefault('b'),d.setdefault('c',3),d.copy()]
        r += [d.pop('a'),d.pop('x',None),d.popitem(),d.copy()]
        r += [d.update([('c',4),('d',5)],c=7,e=8),d.copy()]
        r += [d.update({'b':2,'x':1}),d.copy()]
        r += [d.clear(),d]
        return r
    observe('dict_ops',dict_ops)
    observe('tuple_ops',lambda:((1,2,1).count(1),(1,2,1).index(1),(1,2,1).index(1,1),(1,2,1).index(1,-1)))
    a=[]
    observe('introspection',lambda:[list.append is list.__dict__['append'],type(list.append).__name__,list.append.__objclass__ is list,a.append.__self__ is a,a.append.__module__,a.append.__name__,a.append.__qualname__,a.append.__doc__,list.append.__doc__])
    cases={
      'unbound_noargs':lambda:list.append(), 'unbound_wrongreceiver':lambda:list.append(42,1),
      'append_missing':lambda:[].append(),'append_many':lambda:[].append(1,2),'append_kw':lambda:[].append(x=1),
      'insert_missing':lambda:[].insert(0),'pop_many':lambda:[].pop(1,2),'pop_empty':lambda:[].pop(),
      'pop_range':lambda:[1].pop(2),'pop_type':lambda:[1].pop('x'),'pop_huge':lambda:[1].pop(10**100),
      'index_missing_value':lambda:[1].index(2),'remove_missing_value':lambda:[1].remove(2),
      'clear_many':lambda:[].clear(1),'copy_kw':lambda:[].copy(x=1),'count_missing':lambda:[].count(),
      'get_missing':lambda:{}.get(),'get_many':lambda:{}.get(1,2,3),'get_kw':lambda:{}.get(key=1),
      'setdefault_missing':lambda:{}.setdefault(),'dict_pop_missing':lambda:{}.pop('missing'),
      'popitem_empty':lambda:{}.popitem(),'dict_clear_many':lambda:{}.clear(1),'update_many':lambda:{}.update({},{}),
      'update_noiter':lambda:{}.update(1),'update_bad_element':lambda:{}.update([1]),
      'update_bad_pair':lambda:{}.update([['x']]),'tuple_index_missing':lambda:(1,).index(2),
      'tuple_count_many':lambda:().count(1,2),'extend_noiter':lambda:[].extend(42),
    }
    for name,code in cases.items():observe(name,code)
    return out
if __name__=='__main__':print(json.dumps(observations(),ensure_ascii=False,indent=2))
