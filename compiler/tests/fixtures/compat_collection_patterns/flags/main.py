from pattern_meta import PatternMeta
class SequenceBase(metaclass=PatternMeta):__abc_tpflags__=32
class MappingBase(metaclass=PatternMeta):__abc_tpflags__=64
class Duck:
    def __len__(self):return 2
    def __getitem__(self,key):
        if key>=2:raise IndexError
        return key
class Child(Duck):pass
class Grand(Child):pass

def kind(value):
    match value:
        case [a,b]:return ('sequence',a,b)
        case {}:return 'mapping'
        case _:return 'no'
print(kind(Duck()))
print(SequenceBase.register(Duck)is Duck)
print(kind(Duck()),kind(Child()),kind(Grand()))
print(MappingBase.register(Duck)is Duck)
print(kind(Duck()),kind(Child()),kind(Grand()))
class Future(Duck):pass
print(kind(Future()))
class SM(SequenceBase,MappingBase):
    def __len__(self):return 2
    def __getitem__(self,key):
        if key>=2:raise IndexError
        return key
class MS(MappingBase,SequenceBase):pass
print(kind(SM()),kind(MS()))
print('__abc_tpflags__'in SequenceBase.__dict__,'__abc_tpflags__'in MappingBase.__dict__)
class Ignored(metaclass=PatternMeta):__abc_tpflags__=True
print(kind(Ignored()),'__abc_tpflags__'in Ignored.__dict__)
try:
    class Both(metaclass=PatternMeta):__abc_tpflags__=96
except TypeError as error:print(type(error).__name__,str(error))

# Altering an ordinary attribute cannot confer collection status.
class Pretend:
    __abc_tpflags__=32
    def __len__(self):return 2
    def __getitem__(self,index):return index
print(kind(Pretend()))

