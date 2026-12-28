def enter():
    print('call enter')
    return 7

def exit(kind, value, traceback):
    print('call exit', kind is None)
    return False

class Method:
    def __init__(self, name):
        self.name = name
    def __get__(self, instance, owner):
        print('get', self.name)
        if self.name == 'enter':
            return enter
        return exit

class Manager:
    __enter__ = Method('enter')
    __exit__ = Method('exit')

with Manager() as value:
    print('body', value)

class Empty:
    pass

class OnlyEnter:
    def __enter__(self):
        print('unreachable-enter')

class OnlyExit:
    def __exit__(self, kind, value, traceback):
        print('unreachable-exit')

for manager in [Empty(), OnlyEnter(), OnlyExit()]:
    try:
        with manager:
            print('unreachable')
    except TypeError as error:
        print(error)
