events = []
def effect(label, value):
    global events
    events += [label]
    return value
def decorator(function):
    print('decorator', events, function.__annotate__ is None)
    return function
@decorator
def target(x: effect('x', int) = effect('default', 1), *args: effect('args', str), keyword: effect('keyword', bool) = 2, **kwargs: effect('kwargs', dict)) -> effect('return', None):
    return x
print('defined', events, target(4))
annotations = target.__annotations__
print('first', events, list(annotations), annotations['x'] is int, annotations['return'] is None)
print('cached', target.__annotations__ is annotations, events)
direct = target.__annotate__(2)
print('direct', direct is annotations, list(direct), events)
print(target.__annotate__.__name__, target.__annotate__.__qualname__, target.__annotate__.__code__.co_varnames)
