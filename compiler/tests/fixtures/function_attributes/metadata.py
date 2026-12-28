def decorate(function):
    print('decorator doc', function.__doc__)
    function.route = 42
    function.__dict__['extra'] = 'ok'
    return function
@decorate
def original(value=1):
    "function docs"
    return value + 1
print(original.route, original.extra, original.__name__, original.__qualname__, original.__module__)
namespace = original.__dict__
namespace['__name__'] = 'dictionary shadow'
print(original.__name__, original.__dict__['__name__'])
original.__name__ = 'renamed'
original.__qualname__ = 'Other.renamed'
original.__module__ = 42
original.__doc__ = 99
print(original.__name__, original.__qualname__, original.__module__, original.__doc__, original())
