events=[]
print(type(object.__ne__).__name__,object.__ne__.__objclass__ is object,object.__ne__ is object.__dict__['__ne__'])
class Plain:pass
left=Plain();right=Plain()
print(object.__ne__(left,left),object.__ne__(left,right) is NotImplemented)
class Eq:
    result=None
    def __eq__(self,other):events.append('eq');return self.result
first=Eq();second=Eq()
for value in [True,False,42,None,NotImplemented]:
    Eq.result=value;events.clear()
    result=object.__ne__(first,second)
    print('NotImplemented' if result is NotImplemented else result,events)
Eq.result=NotImplemented;events.clear()
print(first!=second,events)
class Reflected:
    def __eq__(self,other):events.append('right-eq');return True
reflected=Reflected();events.clear()
print(object.__ne__(left,reflected) is NotImplemented,events)
print(left!=reflected,events)
class Explicit(Eq):
    def __ne__(self,other):events.append('explicit-ne');return NotImplemented
events.clear()
print(Explicit()!=Explicit(),events)
class D(dict):
    def __eq__(self,other):events.append('dict-eq');return False
d=D();events.clear()
print(d=={},events)
events.clear()
print(d!={},events)
class Forced(dict):
    __ne__=object.__ne__
    def __eq__(self,other):events.append('forced-eq');return False
events.clear()
print(Forced()!={},events)
for mode in ['missing','extra','keyword']:
    try:
        if mode=='missing':object.__ne__(left)
        elif mode=='extra':object.__ne__(left,right,1)
        else:object.__ne__(left,other=right)
    except TypeError as error:print(mode,str(error))
