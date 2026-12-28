import sys
events=[]
class Pause:
    def __init__(self,label,result): self.label=label; self.result=result
    def __await__(self):
        events.append(('pause',self.label))
        yield self.label
        return self.result
class Values:
    def __init__(self,values,label): self.values=values; self.label=label; self.index=0
    def __aiter__(self):
        events.append(('aiter',self.label))
        return self
    async def __anext__(self):
        events.append(('anext',self.label,self.index))
        if self.index==len(self.values): raise StopAsyncIteration
        value=self.values[self.index]
        self.index+=1
        return await Pause((self.label,self.index),value)
def drive(c):
    labels=[]
    try:
        label=c.send(None)
        while True:
            labels.append(label)
            label=c.send(None)
    except StopIteration as done:
        print(done.value,labels,events,c.cr_frame is None,c.cr_await is None)
    events.clear()

async def simple():
    i='outside'
    result=[i*2 async for i in Values([1,2,3],'list')]
    empty=[i async for i in Values([],'empty')]
    return result,empty,i
drive(simple())

async def mixed():
    i='outer i';j='outer j';last='before'
    result=[(i,j,last) async for i in Values([1,2],'mixed') for j in [3,4]
            if await Pause(('filter',i,j),(last:=i+j)>4)]
    return result,i,j,last
drive(mixed())

async def closures():
    i='outer'
    def original(): return i
    result=[(lambda: (i,original())) async for i in Values([1,2],'closures')]
    return [f() for f in result],i,original()
drive(closures())

async def nested():
    i='outer i';j='outer j'
    result=[[j+i async for j in Values([10,20],i)] async for i in Values([1,2],'outer')]
    return result,i,j
drive(nested())

def key(i):
    events.append(('key',i))
    return i
async def displays():
    mapping={key(i):await Pause(('value',i),i*3) async for i in Values([1,2],'dict')}
    unique={(i,True) async for i in Values([1,1,2],'set')}
    return mapping,len(unique),(1,True) in unique,(2,True) in unique
drive(displays())

async def source(model_fields,received_body):
    for alias,item,field in received_body:
        await Pause(('form',alias),None)
        yield alias,item,field
_extract_form_body=source
async def form_expression(model_fields,received_body):
    return {
        alias: item
        async for alias, item, _ in _extract_form_body(model_fields, received_body)
    }
drive(form_expression([], [('a',1,None),('b',2,None),('a',3,None)]))

async def frame_name():
    return [sys._getframe().f_code.co_name async for i in Values([1],'frame')]
drive(frame_name())

original=ValueError('original')
async def failure():
    i='before'
    try:
        result=[await Pause('item',i) async for i in Values([1,2],'failure')]
    except ValueError as error:
        return i,error is original
    finally:
        events.append(('finally',i))
c=failure()
print(c.send(None),c.send(None))
try:
    c.throw(original)
except StopIteration as done:
    print(done.value,events,c.cr_frame is None)
events.clear()
c=failure()
print(c.send(None),c.close(),events,c.cr_frame is None)
events.clear()

async def interleaved(label):
    i=label
    result=[i async for i in Values([1],label)]
    return label,result,i
a=interleaved('a');b=interleaved('b')
print(a.send(None),b.send(None))
for c in [a,b]:
    try:
        c.send(None)
    except StopIteration as done:
        print(done.value)
print(events)
