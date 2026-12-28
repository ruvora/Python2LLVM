import sys
sys.modules['typing'] = None
events = []
def decorator():
    events.append('decorator')
    return lambda cls: cls
def base():
    events.append('base')
    return object
try:
    @decorator()
    class Missing[T: absent](base()):
        events.append('body')
except ModuleNotFoundError as error:
    print(type(error).__name__, error.name, error.path, str(error))
print(events)
print('T' in globals(), 'Missing' in globals())
