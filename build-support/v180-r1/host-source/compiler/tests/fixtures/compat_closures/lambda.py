def factory(base):
    return lambda x=base, *, scale=2: lambda y: (x + y + base) * scale
outer = factory(7)
inner = outer(scale=3)
print(inner(5), outer.__name__, outer.__qualname__, inner.__qualname__)
print(outer.__defaults__, outer.__kwdefaults__)

def late_binding():
    functions = []
    for number in (1, 2, 3):
        functions += [lambda: number]
    return functions
functions = late_binding()
print(functions[0](), functions[1](), functions[2]())
print(functions[0].__closure__[0] is functions[2].__closure__[0])

def decorate(prefix):
    def decorator(function):
        def wrapped(value=2):
            return prefix + function(value)
        wrapped.__wrapped__ = function
        return wrapped
    return decorator
@decorate(40)
def answer(value):
    return value
print(answer(), answer(5), answer.__wrapped__(6))
