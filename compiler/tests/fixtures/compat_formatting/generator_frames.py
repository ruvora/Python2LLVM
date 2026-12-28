import sys

def captured():
    prefix = 7
    return (prefix + value for value in [1, 2])

g = captured()
frame = g.gi_frame
print(g.__name__, g.__qualname__)
print(g.gi_running, g.gi_suspended, g.gi_yieldfrom)
print(frame.f_code is g.gi_code, frame.f_back is None)
print(g.gi_code.co_name, g.gi_code.co_argcount, g.gi_code.co_posonlyargcount)
print(g.gi_code.co_varnames, g.gi_code.co_freevars)
print('value' in frame.f_locals, frame.f_locals['prefix'])
print(next(g), g.gi_frame is frame, g.gi_running, g.gi_suspended)
print(frame.f_locals['value'], frame.f_back is None)
g.close()
print(g.gi_frame is None, g.gi_suspended)
print(frame.f_locals['value'], frame.f_locals['prefix'])

def inspect(value):
    active = sys._getframe(1)
    print(active is running.gi_frame, running.gi_running, active.f_back is sys._getframe(2))
    return value

running = (inspect(value) for value in [3])
print(next(running), running.gi_frame.f_back is None)
print(next(running, 'done'), running.gi_frame is None)
