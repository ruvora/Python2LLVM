def function():
    pass
annotations = function.__annotations__
annotations['x'] = 42
annotations[1] = 'numeric key'
print(function.__annotations__ is annotations, function.__annotations__)
function.__annotations__ = None
print(function.__annotations__, function.__annotations__ is annotations)
replacement = {'return': None}
function.__annotations__ = replacement
print(function.__annotations__ is replacement)
replacement['x'] = 7
print(function.__annotations__)
