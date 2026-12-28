import sys
def shape(e):
    if e is None:return None
    if isinstance(e,BaseExceptionGroup):return(type(e).__name__,e.message,[shape(x) for x in e.exceptions])
    return(type(e).__name__,str(e))
a=ValueError('a');b=TypeError('b');c=IndexError('c');g=ExceptionGroup('root',[a,b,c]);events=[];saved=[]
def selector(name,typ):
    events.append((name,sys.exception() is (g if not saved else saved[-1])))
    return typ
try:
    try:
        raise g
    except* selector('V',ValueError) as current:
        saved.append(current);events.append(('value',shape(current)))
        raise RuntimeError('new')
    except* selector('T',TypeError) as current:
        saved.append(current);events.append(('type',shape(current)))
        raise
except BaseException as e:
    print('merge',shape(e));print('events',events)
    print('identity',e.exceptions[1].exceptions[0] is b,e.exceptions[1].exceptions[1] is c,e.exceptions[0].__context__ is saved[0])
try:current
except NameError:print('alias cleared')
def fail():raise ValueError('naked')
def naked():
    try:
        fail()
    except* ValueError as wrapped:
        tb=wrapped.__traceback__
        print('frame',type(wrapped).__name__,tb.tb_frame.f_code.co_name,tb.tb_next is None,tb.tb_lineno==naked.__code__.co_firstlineno+3)
        raise
try:naked()
except ExceptionGroup as e:print('naked',shape(e),e.__context__ is None)
seen=[]
def invalid():
    print('late selector',sys.exception() is seen[-1]);return int
try:
    try:raise ValueError('done')
    except* ValueError as e:seen.append(e)
    except* invalid():pass
except TypeError as e:print('late error',str(e),e.__context__ is seen[-1])
def internal_loops():
    events=[]
    try:raise ExceptionGroup('loop',[ValueError('v')])
    except* ValueError:
        for i in range(4):
            if i==1:continue
            if i==3:break
            events.append(i)
        def nested():return 8
        events.append(nested())
    return events
print('loops',internal_loops())
events=[]
try:
    try:raise ExceptionGroup('all',[ValueError('v'),TypeError('t')])
    except* ValueError:events.append('v')
    except* TypeError:events.append('t')
    else:events.append('else')
    finally:events.append('finally')
except BaseException:print('bad')
print('handled',events,sys.exception() is None)

def trace_names(error):
    names=[];tb=error.__traceback__
    while tb is not None:
        names.append(tb.tb_frame.f_code.co_name);tb=tb.tb_next
    return names

def merged_trace():
    try:raise ExceptionGroup('trace',[ValueError('v'),TypeError('t')])
    except* ValueError:raise RuntimeError('new')
try:merged_trace()
except ExceptionGroup as error:print('merged caller traceback',trace_names(error))
try:
    try:raise ExceptionGroup('inline',[ValueError('v'),TypeError('t')])
    except* ValueError:raise RuntimeError('new')
except ExceptionGroup as error:print('merged inline traceback',error.__traceback__ is None)
