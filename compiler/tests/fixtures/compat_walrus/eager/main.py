y = 'before'
result = [(y := i) for i in [0,1,2]]
print(result, y, 'i' in globals())
nested = [[(last := i+j) for j in [0,1]] for i in [0,1]]
print(nested, last, 'j' in globals())
print({(key := i): key+1 for i in [0,1,2]}, key)
print({(member := i) for i in [0,1,2]} == {0,1,2}, member)
print([(visible := i, locals().get('visible')) for i in [0,1]])
def empty():
    values = [(assigned := i) for i in []]
    try:
        return assigned
    except UnboundLocalError:
        return 'unbound'
print(empty())
def captured():
    values = [(assigned := i) for i in [0,1,2]]
    def read():
        return assigned
    return values,read
values,read = captured()
print(values, read(), read.__code__.co_freevars)
global_value = 10
def global_writer():
    global global_value
    return [(global_value := i) for i in [0,1]]
print(global_writer(), global_value)
def outer():
    shared = 10
    def writer():
        nonlocal shared
        values = [(shared := i) for i in [0,1]]
        return values
    values = writer()
    return values,shared
print(outer())
i = 'restore'
try:
    failed = [(committed := i)/(i-1) for i in [0,1,2]]
except ZeroDivisionError:
    print(committed, i)
class Holder:
    def method(self):
        values = [(__last := i) for i in [0,1]]
        return values,__last
print(Holder().method())
events = []
def endpoint(signal):
    events.append(signal)
    return signal if signal else None
signals = [(0,True,None),(1,False,None),(2,True,'provider')]
requested = [(signal,provider,value) for signal,enabled,provider in signals if enabled and (value := endpoint(signal)) is not None]
print(requested, value, events)
