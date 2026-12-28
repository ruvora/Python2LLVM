def function(a, /, b=2, *, c=3):
    return a, b, c
print(function(1), function.__defaults__, function.__kwdefaults__)
function.__defaults__ = (10, 20, 30)
print(function(), function.__defaults__)
keywords = function.__kwdefaults__
keywords['c'] = 9
keywords['unused'] = 100
print(function(), function.__kwdefaults__ is keywords, function.__kwdefaults__)
function.__defaults__ = (4, 5)
function.__kwdefaults__ = {'c': 11, 'ignored': 99}
print(function(), function.__kwdefaults__)
