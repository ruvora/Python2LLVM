import sys
events = []
def effect(label, value):
    global events
    events += [label]
    return value
def fail():
    raise ValueError('failed')
a: effect('a', int) = 1
if False:
    hidden: MissingType
try:
    failed: effect('failed', str) = fail()
except ValueError:
    pass
print('defined', events)
module = sys.modules[__name__]
print('before', '__annotations__' in module.__dict__)
first = module.__annotations__
print('first', list(first), first['a'] is int, '__annotations__' in module.__dict__, events)
b: effect('b', str)
second = module.__annotations__
print('second', first is second, list(second), events)
direct = module.__annotate__(1)
print('direct', list(direct), direct['b'] is str, events)
print(len(__conditional_annotations__), 0 in __conditional_annotations__, 3 in __conditional_annotations__)
class Example:
    T = int
    a: effect('class a', T)
    if False:
        hidden: MissingType
    def method(self, x: T):
        return x
print('class defined', events)
annotations = Example.__annotations__
print(list(annotations), annotations['a'] is int, Example.__annotations__ is annotations)
print(Example.__annotate__.__code__.co_freevars)
print(type(Example.__annotate__.__closure__[0].cell_contents) is dict, type(Example.__annotate__.__closure__[1].cell_contents) is set)
Example.T = str
print(Example.__annotations__['a'] is int, Example.__annotate__(2)['a'] is str)
print(Example.method.__annotations__['x'] is str)
