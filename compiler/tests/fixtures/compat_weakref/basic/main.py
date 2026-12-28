import _weakref as w
import sys
class Link:
    __slots__ = ('prev', 'next', 'key', '__weakref__')
a=Link();b=Link();a.key='a';b.key='b'
a.prev=w.proxy(b);a.next=b;b.prev=w.proxy(a);b.next=a
p=w.proxy(a);r=w.ref(a)
print(w.ref is w.ReferenceType, type(p) is w.ProxyType, p.__class__ is Link)
print(w.proxy(a) is p, w.ref(a) is r, r() is a)
print(p.prev.key,p.next.key,b.prev.key)
p.key='changed';print(a.key,b.prev.key)
del p.key
try: print(a.key)
except AttributeError: print('deleted')
a.key='restored'
refs=w.getweakrefs(a)
print(len(refs),refs[0] is r,refs[1] is p,a.__weakref__ is r)
print(w.getweakrefcount(a),w.getweakrefcount(1),w.getweakrefs(1))
print(isinstance(p,Link),isinstance(p,w.ProxyType),isinstance(p,object),isinstance(a,w.ProxyType))
print('_weakref' in sys.builtin_module_names,w.__spec__.origin,w.proxy.__self__ is w)
class D(dict):
    def __getitem__(self,key): raise RuntimeError('must not call')
    def __missing__(self,key): raise RuntimeError('must not call')
d=D();d['live']=r
print(w._remove_dead_weakref(d,'live'),w._remove_dead_weakref(d,'missing'),len(d))
d['bad']=1
try: w._remove_dead_weakref(d,'bad')
except TypeError as e: print(type(e).__name__,str(e))
for t in (w.ProxyType,w.CallableProxyType):
    try: t()
    except TypeError as e: print(type(e).__name__,str(e))
