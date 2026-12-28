def mark(name, value):
    print(name)
    return value

def f(*args, **kwargs):
    print(args, kwargs)

class Star:
    def __iter__(self):
        print('star iter')
        return iter([1, 2])
    def __len__(self):
        print('star len')
        return 2

print('single')
f(*mark('star value', Star()), key=mark('keyword', 4))
print('mixed')
f(mark('first', 0), *mark('star value', Star()), key=mark('keyword', 4))
print('multiple')
f(*Star(), *Star(), key=mark('keyword', 4))
print('text order differs from evaluation order')
f(key=mark('keyword', 4), *mark('star value', Star()))

class Mapping:
    def keys(self):
        print('mapping keys')
        return ['b', 'a']
    def __getitem__(self, key):
        print('mapping get', key)
        return key + '!'

f(*mark('star value', Star()), **Mapping(), tail=mark('tail', 9))
f(*(), **{}, a=1, **{'b': 2}, c=3)
f(*(value * 2 for value in [1, 2, 3]), **{'result': True})

class Owner:
    def method(self, *args, **kwargs):
        print('method', args, kwargs)

Owner().method(*[1, 2], **{'key': 3})

def nested(prefix):
    def captured(*args, **kwargs):
        print(prefix, args, kwargs)
    captured(*[1], **{'two': 2})

nested('closure')
