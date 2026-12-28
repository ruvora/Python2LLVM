class Example:
    __class__ = 42
    def read(self):
        return __class__
    def nested(self):
        return lambda: __class__
    early = lambda: __class__
    try:
        early()
    except NameError as error:
        print(type(error).__name__, str(error))
print(Example().read() is Example, Example().nested()() is Example)
print(Example.early() is Example, Example.__class__ is type)
print(Example.read.__closure__[0] is Example.early.__closure__[0])
print(Example.read.__code__.co_freevars, Example.nested.__code__.co_freevars)
print(getattr(Example, '__classcell__', 'absent'))

class Descriptor:
    def __set_name__(self, owner, name):
        print('set_name', owner.read.__closure__[0].cell_contents is owner)
class Meta(type):
    def __new__(metaclass, name, bases, namespace):
        cell = namespace['__classcell__']
        created = type.__new__(metaclass, name, bases, namespace)
        print('new', cell.cell_contents is created, '__classcell__' in namespace)
        return created
class Constructed(metaclass=Meta):
    marker = Descriptor()
    def read(self):
        return __class__
print(Constructed().read() is Constructed, type(Constructed) is Meta)
