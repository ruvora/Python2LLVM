import pkg
print('child initializing', __spec__._initializing, __spec__.parent, pkg.__spec__._initializing)
value = 42
