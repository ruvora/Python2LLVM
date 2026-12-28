def mark(name, value):
    print(name)
    return value

print({**{'a': 1}, 'b': 2, **{'a': 3, 'c': 4}})
print({True: 'first', **{1: 'second'}, 1.0: 'third'})
print({**{1: 2}, 'key': 3})

try:
    print({[]: 1, 'later': mark('same run evaluated', 2)})
except TypeError:
    print('unhashable key')
try:
    print({[]: 1, **{'later': mark('next run must not execute', 2)}})
except TypeError:
    print('unhashable key before mapping')

class Mapping:
    def __init__(self):
        self.names = ['a', 'b']
    def keys(self):
        print('keys')
        return self.names
    def __getitem__(self, key):
        print('get', key)
        if key == 'a':
            self.names[1] = 'c'
        return key + '!'

print({'before': mark('before value', 0), **Mapping(), 'after': mark('after value', 9)})
try:
    print({**mark('bad mapping', 1), 'after': mark('must not execute', 2)})
except TypeError as error:
    print(error)

class Missing:
    pass

try:
    print({**Missing()})
except TypeError as error:
    print(error)

class Failure:
    def keys(self):
        return ['x']
    def __getitem__(self, key):
        raise KeyError('original')

try:
    print({**Failure()})
except KeyError as error:
    print(error.args)

class AttributeFailure:
    def keys(self):
        raise AttributeError('body')

try:
    print({**AttributeFailure()})
except TypeError as error:
    print(error)
