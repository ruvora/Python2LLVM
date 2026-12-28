from types import DynamicClassAttribute as D

events=[]
def first(self):
    "first documentation"
    return 1
def second(self):
    "second documentation"
    return 2
class Descriptor(D):
    def __init__(self,*args,**kwargs):
        events.append(('init',len(args),len(kwargs)))
        super().__init__(*args,**kwargs)
    def __get__(self,instance,owner=None):
        events.append(('sub-get',instance is None))
        return super().__get__(instance,owner)
    def __set_name__(self,owner,name):
        events.append(('name',owner.__name__,name))
        self.named=name
class Owner:
    value=Descriptor(first)
instance=Owner()
print(events)
events.clear()
original=Owner.__dict__['value']
clone=original.getter(second)
print(type(clone) is Descriptor,clone.__doc__,clone.overwrite_doc,events)
print('named' in clone.__dict__,'named' in original.__dict__)
print(instance.value,clone.__get__(instance))
original.fget=second
original.__doc__='assigned'
print(instance.value,original.__doc__)
original.__isabstractmethod__=True
print(Owner.value is original)
original.__isabstractmethod__=False
for action in ['class','get','set','delete']:
    try:
        if action=='class':D().__get__(None,Owner)
        elif action=='get':D().__get__(instance)
        elif action=='set':D().__set__(instance,1)
        else:D().__delete__(instance)
    except AttributeError as error:
        print(action,str(error),error.args)
try:
    D(1).__get__(instance)
except TypeError as error:
    print('noncallable',str(error))

class RejectDoc:
    @property
    def __doc__(self):
        events.append('get-doc')
        raise ValueError('documentation callback')
try:D(RejectDoc())
except ValueError as error:print(str(error),events[-1])
print(D(RejectDoc(),doc='explicit').__doc__)
