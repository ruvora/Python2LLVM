print('child init')
from . import value
printer = print
def add(x, y=value):
    return x + y
class Counter:
    def __init__(self, value):
        self.value = value
    def read(self):
        return self.value + value
