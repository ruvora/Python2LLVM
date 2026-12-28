class Manager:
    def __init__(self, name, suppress=False):
        self.name = name
        self.suppress = suppress
    def __enter__(self):
        print('enter', self.name)
        return [7, 9]
    def __exit__(self, kind, value, traceback):
        if kind is None:
            print('exit', self.name, 'normal', value is None, traceback is None)
        else:
            print('exit', self.name, kind.__name__, value.args, traceback.tb_frame.f_code.co_name, traceback.tb_lineno)
        return self.suppress

with Manager('one') as (left, right):
    print('body', left, right)
with Manager('outer'), Manager('inner'):
    print('nested')
with Manager('suppressed', True):
    raise ValueError('body-error')
print('continued')
try:
    with Manager('propagated'):
        raise TypeError('unchanged')
except TypeError as error:
    print('caught', error)
try:
    with Manager('target') as (only,):
        print('unreachable')
except ValueError as error:
    print('target-error', error)
