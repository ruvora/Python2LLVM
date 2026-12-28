from pattern_meta import PatternMeta
class SequenceBase(metaclass=PatternMeta):__abc_tpflags__=32
class MappingBase(metaclass=PatternMeta):__abc_tpflags__=64
class NoLength(SequenceBase):pass
class Negative(SequenceBase):
    def __len__(self):return -1
class WrongLength(SequenceBase):
    def __len__(self):return 'bad'
class Lying(SequenceBase):
    def __len__(self):return 2
    def __iter__(self):return iter([1])
def fixed(value):
    match value:
        case [a,b]:return a,b
        case _:return 'no'
for value in [NoLength(),Negative(),WrongLength(),Lying()]:
    try:print(fixed(value))
    except (TypeError,ValueError)as error:print(type(error).__name__,str(error))
class BadGet(MappingBase):
    def __len__(self):return 1
    def get(self,key,default):raise KeyError('body')
def mapped(value):
    match value:
        case {'a':captured}:return captured
        case _:return 'no'
try:mapped(BadGet())
except KeyError as error:print(type(error).__name__,str(error))
class MissingGet(MappingBase):
    def __len__(self):return 1
try:mapped(MissingGet())
except AttributeError as error:print(type(error).__name__,str(error),error.name)
class KeyValues:
    FIRST='a'
    SECOND='a'
def duplicate(value):
    match value:
        case {KeyValues.FIRST:first,KeyValues.SECOND:second}:return first,second
        case _:return 'no'
print(duplicate({'a':1}))

