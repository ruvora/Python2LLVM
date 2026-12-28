class NeverBool:
    def __bool__(self):
        raise ValueError('normal-exit-must-not-test-truth')

class Manager:
    def __enter__(self):
        print('enter')
        return 1
    def __exit__(self, kind, value, traceback):
        print('exit', kind is None)
        return NeverBool()

def returning():
    with Manager():
        return ['return-value']

print(returning())
for item in [1, 2]:
    with Manager():
        if item == 1:
            continue
        break
else:
    print('unreachable-loop-else')
print('loop-done')

class Replacing:
    def __enter__(self):
        return self
    def __exit__(self, kind, value, traceback):
        raise KeyError('exit-error')

try:
    with Replacing():
        raise ValueError('body-error')
except KeyError as error:
    print(error, type(error.__context__).__name__, error.__context__.args)

class Bare:
    def __enter__(self):
        return self
    def __exit__(self, kind, value, traceback):
        raise

original = ValueError('original')
try:
    with Bare():
        raise original
except ValueError as error:
    print(error is original, error.__traceback__.tb_frame.f_code.co_name)
