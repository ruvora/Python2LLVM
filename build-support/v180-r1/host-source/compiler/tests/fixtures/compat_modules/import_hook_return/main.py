import builtins
saved = builtins.__import__
class Child:
    value = 77
class Root:
    child = Child()
replacement = Root()
def hook(name, globals, locals, fromlist, level):
    if name == 'pkg.child':
        return replacement
    if name == 'dependency':
        return replacement.child
    return saved(name, globals, locals, fromlist, level)
builtins.__import__ = hook
import pkg.child as alias
from dependency import value
print(alias is replacement.child, value)
builtins.__import__ = saved
