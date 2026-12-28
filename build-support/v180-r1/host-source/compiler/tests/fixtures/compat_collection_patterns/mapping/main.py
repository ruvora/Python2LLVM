from pattern_meta import PatternMeta
from types import MappingProxyType
events=[]
class MappingBase(metaclass=PatternMeta): __abc_tpflags__=64
class Mapping(MappingBase):
    def __init__(self,values):self.values=values
    def __len__(self):events.append('len');return len(self.values)
    def get(self,key,default):events.append(('get',key,type(default).__name__));return self.values.get(key,default)
    def keys(self):events.append('keys');return list(self.values)
    def __getitem__(self,key):events.append(('item',key));return self.values[key]
def extract(value):
    match value:
        case {'a':a,'b':b,**rest}:return a,b,rest
        case _:return 'no'
for value in [Mapping({'a':1,'b':2,'c':3}),Mapping({'a':1}),Mapping({'a':1,'c':3}),{'a':4,'b':5,'c':6},MappingProxyType({'a':7,'b':8,'c':9})]:
    events.clear();print(extract(value),events)
def empty(value):
    match value:
        case {}:return True
        case _:return False
class Bare(MappingBase):pass
print(empty(Bare()),empty([]))
class Constants:
    FIRST='a'
    SECOND='a'
def duplicate(value):
    match value:
        case {Constants.FIRST:a,Constants.SECOND:b}:return a,b
        case _:return 'no'
try:duplicate({'a':1,'b':2})
except ValueError as error:print(type(error).__name__,str(error))

# Actual source shape at pdb._ensure_valid_message.
def valid_message(msg):
    match msg:
        case {'message':str(),'type':str()}:return 'message'
        case {'help':str()}:return 'help'
        case _:return 'other'
print([valid_message(value)for value in [{'message':'ready','type':'info','extra':1},{'help':'x'},{'message':17,'type':'info'}]])

