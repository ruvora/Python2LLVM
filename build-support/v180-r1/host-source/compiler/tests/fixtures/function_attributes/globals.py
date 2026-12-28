import __main__ as main
import builtins
__name__ = None
def function():
    return value
class C:
    pass
value = 4
print(function.__module__, C.__module__, function.__globals__ is main.__dict__)
print(function.__builtins__ is builtins.__dict__, function.__closure__, function())
function.__globals__['value'] = 9
print(value, function())
