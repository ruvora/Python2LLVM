import builtins
saved = builtins.__import__
def hook(name, globals, locals, fromlist, level):
    if name == 'pkg.child' or level:
        print('relative hook', name, globals['__name__'], fromlist, level)
    return saved(name, globals, locals, fromlist, level)
builtins.__import__ = hook
import pkg.child
print(pkg.child.answer)
builtins.__import__ = saved
