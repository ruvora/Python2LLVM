from types import DynamicClassAttribute as D
import types

events=[]
def getter(self):
    "getter documentation"
    events.append('get')
    return self._value
def setter(self,value):
    events.append(('set',value))
    self._value=value
    return 100
def deleter(self):
    events.append('delete')
    self._value=-1
    return 200
def replacement(self):
    "replacement documentation"
    return 99

print(D.__name__,D.__module__,D.__bases__==(object,))
print(D.__init__.__module__,D.__init__.__globals__ is types.__dict__)
print(D.__init__.__code__.co_firstlineno,D.__get__.__code__.co_firstlineno)
empty=D()
print(empty.__doc__==None.__doc__,empty.overwrite_doc,empty.__isabstractmethod__)
print(D(1).__doc__==int.__doc__,D(False).__doc__==bool.__doc__)
for doc in [None,'','manual']:
    current=D(getter,doc=doc)
    first=current.getter(replacement)
    second=current.setter(setter)
    third=current.deleter(deleter)
    print(current.__doc__,current.overwrite_doc,first.__doc__,first.overwrite_doc)
    print(first.fget is replacement,second.fset is setter,third.fdel is deleter)

class Meta(type):
    def __getattr__(cls,name):
        events.append(('virtual',name))
        return 'class-'+name
class Owner(metaclass=Meta):
    value=D(getter,setter,deleter)
owner=Owner()
owner.__dict__['value']='shadow'
owner.value=7
print(owner.value,Owner.value,events)
events.clear()
del owner.value
print(owner.value,events)
print('value' in owner.__dict__,owner.__dict__['value'])
descriptor=Owner.__dict__['value']
print(descriptor.__set__(owner,4),descriptor.__delete__(owner))
descriptor.__isabstractmethod__=True
print(Owner.value is descriptor)
descriptor.__isabstractmethod__=False
getter.__isabstractmethod__=True
print(descriptor.__isabstractmethod__,D(getter).__isabstractmethod__)
getter.__dict__.pop('__isabstractmethod__')
print(hasattr(descriptor,'__set_name__'))
print(types.GenericAlias is type(list[int]),types.MappingProxyType is type(Owner.__dict__))
