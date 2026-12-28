value = 3
del value
try:
    print(value)
except NameError as error:
    print(type(error).__name__, error.name)
try:
    del len
except NameError as error:
    print(error.name)

def closures():
    value = 'captured'
    def read():
        return value
    def clear():
        nonlocal value
        del value
    clear()
    try:
        read()
    except NameError as error:
        print(type(error).__name__, error.name)
    try:
        del value
    except UnboundLocalError as error:
        print(type(error).__name__, error.name)
    value = 'restored'
    print(read())

closures()
items = [1, 2, 3]
del items[-1]
print(items)

class Index:
    def __index__(self):
        items.append(9)
        return -1

del items[Index()]
print(items)
try:
    del items[20]
except IndexError as error:
    print(error)
try:
    del items[1.5]
except TypeError as error:
    print(error)

mapping = {'x': 1, 'y': 2}
del mapping['x']
print(mapping)
try:
    del mapping[7]
except KeyError as error:
    print(error.args)

class Owner:
    def __init__(self):
        self.value = 4
    @property
    def field(self):
        return self.value
    @field.deleter
    def field(self):
        print('property deletion', self.value)
        self.value = None

owner = Owner()
del owner.field
print(owner.value)
del owner.value
print(hasattr(owner, 'value'))

class Custom:
    def __delitem__(self, key):
        print('custom deletion', key)
        return 42

del Custom()['key']
first = 1
try:
    del (first, absent)
except NameError as error:
    print(error.name)
try:
    print(first)
except NameError as error:
    print(error.name)
