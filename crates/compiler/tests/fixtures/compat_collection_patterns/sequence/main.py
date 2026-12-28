from pattern_meta import PatternMeta
events=[]
class SequenceBase(metaclass=PatternMeta): __abc_tpflags__=32
class Iterator:
    def __init__(self,values):self.values=values;self.index=0
    def __iter__(self):events.append('iterator iter');return self
    def __len__(self):events.append('iterator len');return len(self.values)-self.index
    def __next__(self):
        events.append(('next',self.index))
        if self.index==len(self.values):raise StopIteration
        value=self.values[self.index];self.index+=1;return value
class Sequence(SequenceBase):
    def __init__(self,values):self.values=values
    def __len__(self):events.append('sequence len');return len(self.values)
    def __iter__(self):events.append('sequence iter');return Iterator(self.values)
    def __getitem__(self,index):events.append(('getitem',index));return self.values[index]
def fixed(value):
    match value:
        case [a,b]:return (a,b)
        case _:return 'no'
def allwild(value):
    match value:
        case [_,_]:return True
        case _:return False
def star(value):
    match value:
        case [a,*middle,b]:return (a,middle,b)
        case _:return 'no'
def whole(value):
    match value:
        case [*middle]:return middle
        case _:return 'no'
def wildcard(value):
    match value:
        case [a,*_,b]:return (a,b)
        case _:return 'no'
def wildonly(value):
    match value:
        case [*_]:return True
        case _:return False
def empty(value):
    match value:
        case []:return True
        case _:return False
for function,items in [(fixed,[1,2]),(allwild,[1,2]),(star,[1,2,3]),(whole,[1,2]),(wildcard,[1,2,3]),(wildonly,[1,2]),(empty,[])]:
    events.clear()
    print(function.__name__,function(Sequence(items)),events)
print(fixed([7,8]),fixed((9,10)),fixed('ab'),fixed(b'ab'),fixed(iter([1,2])))

def nested(value):
    match value:
        case ([1|2 as first,*middle],{'last':last}):return first,middle,last
        case _:return 'no'
print(nested(([2,3,4],{'last':5})))

def suspended(value):
    match value:
        case [first,*rest]:
            reply=yield first
            yield rest,reply
        case _:
            yield 'no'
g=suspended([7,8,9]);print(next(g),g.send('reply'),list(g))

