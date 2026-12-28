def side():
    print('later expression')
    return 3

def f(*args, **kwargs):
    print('called', args, kwargs)

try:
    f(*3, key=side())
except TypeError as error:
    print(error)
try:
    f(0, *3, key=side())
except TypeError as error:
    print(error)

class BrokenIterable:
    def __iter__(self):
        raise TypeError('user iter error')

try:
    f(*BrokenIterable(), key=side())
except TypeError as error:
    print(error)
try:
    f(0, *BrokenIterable(), key=side())
except TypeError as error:
    print(error)

try:
    f(**3)
except TypeError as error:
    print(error)
try:
    f(**{1: 2}, key=side())
except TypeError as error:
    print(error)
try:
    f(**{1: 2}, **{1: 3}, key=side())
except TypeError as error:
    print(error)

class Repeated:
    def keys(self):
        print('keys')
        return ['a', 'a']
    def __getitem__(self, key):
        print('get', key)
        return 7

def named(label):
    print('keyword run', label)
    return 1

try:
    f(**{'a': 1}, a=named('a'), b=named('b'), **side())
except TypeError as error:
    print(error)

try:
    f(**Repeated(), key=side())
except TypeError as error:
    print(error)
try:
    f(a=1, **Repeated(), key=side())
except TypeError as error:
    print(error)

class Missing:
    pass

try:
    f(**Missing())
except TypeError as error:
    print(error)

class BadKeys:
    def keys(self):
        return 1

try:
    f(**BadKeys())
except TypeError as error:
    print(error)

class KeyFailure:
    def keys(self):
        return ['x']
    def __getitem__(self, key):
        raise KeyError('body')

try:
    f(**KeyFailure())
except TypeError as error:
    print(error)

class AttributeFailure:
    def keys(self):
        raise AttributeError('body')

try:
    f(**AttributeFailure())
except TypeError as error:
    print(error)
