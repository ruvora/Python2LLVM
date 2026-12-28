class Values:
    def __iter__(self):
        print('iter')
        return iter([1, 2])
    def __len__(self):
        print('len')
        return 2

print([0, *Values(), 3])
print((*Values(), 4))
print({*Values(), 3} == {1, 2, 3})
print([*{'a': 1, 'b': 2}, *'한🙂'])
print([*(value * 2 for value in [1, 2])])
print((*[],), {*[], 1} == {1})

def mark(label):
    print(label)
    return 3

try:
    result = [*1, mark('must not execute')]
except TypeError as error:
    print(error)
try:
    result = {*1, mark('must not execute')}
except TypeError as error:
    print(error)
try:
    result = {[], mark('set prefix group evaluated'), *()}
except TypeError:
    print('prefix unhashable')
try:
    result = {*(), [], mark('set later group must not execute')}
except TypeError:
    print('later unhashable')

class Broken:
    def __iter__(self):
        raise TypeError('original iterator error')

try:
    print([*Broken()])
except TypeError as error:
    print(error)
