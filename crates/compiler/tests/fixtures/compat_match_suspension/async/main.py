events=[]
class Pause:
    def __init__(self,label): self.label=label
    def __await__(self):
        events.append(('await',self.label))
        value=yield self.label
        events.append(('resume',self.label))
        return value
class Record:
    __match_args__=('value',)
    def __init__(self,value): self.value=value

def subject(value):
    events.append('subject')
    return value

async def choose(value):
    try:
        match subject(value):
            case Record(captured) if captured > 0:
                result=await Pause('record')
                return captured,result
            case None:
                return 'none'
            case 1 | 2 as number:
                result=await Pause('number')
                return number,result
            case other:
                await Pause('other')
                return type(other).__name__
    finally:
        events.append('finally')

for value in [Record(3),2,'text']:
    events.clear()
    c=choose(value)
    print(c.send(None),events)
    try:
        c.send(42)
    except StopIteration as error:
        print(error.value,events,c.cr_frame is None,c.cr_await is None)
events.clear()
c=choose(None)
try:
    c.send(None)
except StopIteration as error:
    print(error.value,events)

async def stream(value):
    try:
        match subject(value):
            case 1:
                result=await Pause('stream')
                yield result
                yield 'second'
            case None:
                yield 'none'
            case _:
                yield 'other'
    finally:
        events.append('stream finally')
events.clear()
g=stream(1)
step=g.__anext__()
print(step.send(None),events)
try:
    step.send(9)
except StopIteration as error:
    print(error.value,events,g.ag_await is None)
try:
    g.aclose().send(None)
except StopIteration as error:
    print(error.value,events,g.ag_frame is None)

async def caught():
    match 1:
        case 1:
            try:
                await Pause('throw')
            except ValueError as error:
                await Pause('handler')
                return str(error)
events.clear()
c=caught()
print(c.send(None),c.throw(ValueError('injected')))
try:
    c.send(None)
except StopIteration as error:
    print(error.value,events)
