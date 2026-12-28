import _weakref as w
import _operator as op
class Box:
    def __init__(self,n): self.n=n
    def __str__(self): return 'box='+str(self.n)
    def __len__(self): return self.n
    def __bool__(self): return self.n!=0
    def __add__(self,x): return self.n+x
    def __radd__(self,x): return x+self.n
    def __eq__(self,x): return self.n==x.n
    def __getitem__(self,k): return k
    def __setitem__(self,k,v): self.k=k;self.v=v
    def __delitem__(self,k): self.k=k
    def __contains__(self,x): return x==self.n
    def __iter__(self): return iter((self.n,9))
    def __index__(self): return self.n
b=Box(3);p=w.proxy(b);b2=Box(3);p2=w.proxy(b2)
print(str(p),len(p),bool(p),p+4,4+p,p==p2,p==b)
print(3 in p,4 in p,list(p),op.index(p),int(p))
print(p[7]==7)
p[4]=8;print(b.k,b.v);del p[5];print(b.k)
p[p2]=p2;print(b.k is p2,b.v is p2,p[p2] is b2)
try: d={p:1}
except TypeError as e: print(type(e).__name__,str(e))
try: next(p)
except TypeError as e: print(type(e).__name__,str(e))
class F:
    def __call__(self,x=6): return x+1
f=F();q=w.proxy(f)
print(type(q) is w.CallableProxyType,q(),q(x=10))
F.__call__=None
try: q()
except TypeError: print('target not callable')
class Change: pass
c=Change();old=w.proxy(c)
Change.__call__=lambda self:42
print(w.proxy(c) is old,type(old) is w.ProxyType)
try: old()
except TypeError as e: print(type(e).__name__,str(e))
