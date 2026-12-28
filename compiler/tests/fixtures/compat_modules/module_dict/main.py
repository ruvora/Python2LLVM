import dependency
view = dependency.__dict__
view['value'] = 9
dependency.extra = 10
print(type(view).__name__, view is dependency.__dict__, view is dependency.snapshot)
print(dependency.value, dependency.read(), view['extra'])
view['__dict__'] = 'global shadow'
print(dependency.__dict__ is view, dependency.read_shadow())
