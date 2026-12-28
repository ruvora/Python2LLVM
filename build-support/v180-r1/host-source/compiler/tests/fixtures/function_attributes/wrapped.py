def function():
    return 3
function.__wrapped__ = 42
old = function.__dict__
replacement = {'fresh': 7}
function.__dict__ = replacement
print(old['__wrapped__'], function.fresh, function.__dict__ is replacement)
print('__wrapped__' in function.__dict__, function())
function.__wrapped__ = None
print(function.__wrapped__, replacement['__wrapped__'])
