error = StopIteration(1)
old = error.args
print(old is error.args, error.value)
new = (7, 8)
error.args = new
print(error.args is new, error.value)
error.value = 9
print(error.args, error.value)
error.args = [3, 4]
print(error.args)
first = ValueError('first')
second = TypeError('second')
second.__context__ = first
second.__cause__ = None
print(second.__context__ is first, second.__cause__ is None, second.__suppress_context__)
try:
    second.__suppress_context__ = 1
except TypeError:
    print('bool-only')
try:
    raise error
except StopIteration as caught:
    print(caught is error, caught.args, caught.value)
