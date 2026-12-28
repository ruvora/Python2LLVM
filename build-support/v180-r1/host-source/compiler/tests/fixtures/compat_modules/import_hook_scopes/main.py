import builtins
saved = builtins.__import__
def hook(name, globals, locals, fromlist, level):
    if name == 'dependency':
        print('hook', name, globals['__name__'], type(locals).__name__, locals is globals, fromlist, level)
        if locals is not None:
            locals['x'] = 9
    return saved(name, globals, locals, fromlist, level)
builtins.__import__ = hook
def __import__(name, globals, locals, fromlist, level):
    print('incorrect global import hook')
x = 1
import dependency
print('module', x)
def read():
    x = 1
    import dependency
    print('function', x)
read()
class C:
    x = 1
    import dependency
    print('class', x)
builtins.__import__ = saved
