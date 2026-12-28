import sys
print(globals() is sys._getframe().f_globals, locals() is globals())

def fn():
    value = 1
    first = locals()
    value = 2
    second = locals()
    print(first['value'], second['value'], first is second)
    first['value'] = 99
    print(value)
    snapshots = [locals() for item in [3, 4]]
    print(snapshots[0]['item'], snapshots[1]['item'], 'item' in locals())
    print(globals() is sys._getframe().f_globals)

fn()
snapshots = [locals() for item in [5, 6]]
print(snapshots[0], snapshots[1], 'item' in globals())

class Owner:
    marker = 7
    namespace = locals()
    print(namespace is locals(), namespace['marker'])
    snapshots = [locals() for item in [8]]
    print(snapshots[0], namespace is locals(), 'item' in locals())

try:
    globals(1)
except TypeError as error:
    print(error)
try:
    locals(value=1)
except TypeError as error:
    print(error)
