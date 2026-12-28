import builtins
import pkg.child
top = builtins.__import__(name='pkg.child', globals=None, locals=None, fromlist=(), level=0)
child = builtins.__import__(name='pkg.child', globals=None, fromlist=('answer',))
relative = builtins.__import__(name='child', globals={'__package__': 'pkg'}, fromlist=('answer',), level=1)
print(top is pkg, child is pkg.child, relative is child, child.answer)
