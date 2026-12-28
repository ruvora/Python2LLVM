events=[]
class Meta(type):
    def __getattribute__(cls,name):
        if name=='__reduce__':events.append('class-'+name)
        return super().__getattribute__(name)
class Custom(metaclass=Meta):
    def __getattribute__(self,name):
        if name=='__reduce__':events.append('instance-'+name)
        return super().__getattribute__(name)
    def __reduce__(self):events.append('reduce');return 42
value=Custom()
print(type(object.__reduce_ex__).__name__,object.__reduce_ex__.__objclass__ is object,object.__dict__['__reduce_ex__'] is object.__reduce_ex__)
print(object.__reduce_ex__(value,4),events)
class Property:
    @property
    def __reduce__(self):
        events.append('getter')
        return lambda:'property-result'
events.clear()
print(object.__reduce_ex__(Property(),4),events)
class Invalid:__reduce__=17
class Raises:
    @property
    def __reduce__(self):
        events.append('getter')
        raise ValueError('getter failure')
class Index:
    def __index__(self):events.append('index');return 4
events.clear()
print(object.__reduce_ex__(value,Index()),events)
for name in ['invalid-protocol','huge-protocol','noncallable','getter','missing','keyword']:
    events.clear()
    try:
        if name=='invalid-protocol':object.__reduce_ex__(value,'bad')
        elif name=='huge-protocol':object.__reduce_ex__(value,1<<100)
        elif name=='noncallable':object.__reduce_ex__(Invalid(),4)
        elif name=='getter':object.__reduce_ex__(Raises(),4)
        elif name=='missing':object.__reduce_ex__(value)
        else:object.__reduce_ex__(value,protocol=4)
    except (TypeError,OverflowError,ValueError) as error:print(name,type(error).__name__,str(error),events)
