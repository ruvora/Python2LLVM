separator = '|'
method = separator.join
print(method.__name__, method.__qualname__, method.__module__, method.__self__ == separator)
print(method(['한', '🙂', 'tail']))
print(''.join(('a', 'b')), '-'.join('한🙂'))

class Items:
    def __init__(self):
        self.index = 0
    def __iter__(self):
        print('iter')
        return self
    def __len__(self):
        print('len')
        raise TypeError('fallback')
    def __length_hint__(self):
        print('hint')
        return 3
    def __next__(self):
        print('next', self.index)
        if self.index == 2:
            raise StopIteration
        self.index += 1
        return str(self.index)

print(','.join(Items()))

class LaterFailure:
    def __init__(self):
        self.first = True
    def __iter__(self):
        return self
    def __next__(self):
        if self.first:
            self.first = False
            return 1
        raise ValueError('iteration wins before item validation')

try:
    ''.join(LaterFailure())
except ValueError as error:
    print(error)
try:
    ''.join([1])
except TypeError as error:
    print(error)
try:
    ''.join(None)
except TypeError as error:
    print(error)
try:
    ''.join(iterable=[])
except TypeError as error:
    print(error)
