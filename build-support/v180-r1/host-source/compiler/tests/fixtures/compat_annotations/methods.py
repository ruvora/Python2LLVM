def inspect(function):
    print('early', function.__annotations__['x'] is int, function.__annotate__.__code__.co_freevars)
    return function
class Example:
    T = int
    @inspect
    def early(self, x: T):
        return x
    def late(self, x: T, __private: T = 1) -> T:
        return x
Example.T = str
print(Example.early.__annotations__['x'] is int, Example.early.__annotate__(1)['x'] is str)
annotations = Example.late.__annotations__
print(list(annotations), annotations['x'] is str, annotations['_Example__private'] is str, annotations['return'] is str)
print(Example.late.__closure__ is None, Example.late.__annotate__.__code__.co_freevars)
cell = Example.late.__annotate__.__closure__[0]
print(type(cell.cell_contents) is dict, cell.cell_contents['T'] is str)
Example.T = bool
print(cell.cell_contents['T'] is bool, Example.late.__annotations__['x'] is str, Example.late.__annotate__(2)['x'] is bool)
class Constant:
    def method(x: None):
        pass
print(Constant.method.__annotate__.__code__.co_freevars, type(Constant.method.__annotate__.__closure__[0].cell_contents) is dict, Constant.method.__annotations__['x'])
class Names:
    def method(x: __qualname__):
        pass
try:
    Names.method.__annotations__
except NameError as error:
    print(type(error).__name__, error.name)
