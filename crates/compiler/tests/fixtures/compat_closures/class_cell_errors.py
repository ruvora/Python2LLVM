class Invalid(type):
    def __new__(metaclass, name, bases, namespace):
        namespace['__classcell__'] = None
        return type.__new__(metaclass, name, bases, namespace)
try:
    class InvalidCell(metaclass=Invalid):
        def read(self):
            return __class__
except TypeError as error:
    print(type(error).__name__, str(error))

class Missing(type):
    def __new__(metaclass, name, bases, namespace):
        return type.__new__(metaclass, name, bases, {'__module__': namespace['__module__'], '__qualname__': namespace['__qualname__']})
try:
    class MissingCell(metaclass=Missing):
        def read(self):
            return __class__
except RuntimeError as error:
    print(type(error).__name__, str(error))

class Different(type):
    def __new__(metaclass, name, bases, namespace):
        type.__new__(metaclass, name, bases, namespace)
        return type.__new__(metaclass, 'Other', bases, {'__module__': '__main__', '__qualname__': 'Other'})
try:
    class DifferentCell(metaclass=Different):
        def read(self):
            return __class__
except TypeError as error:
    print(type(error).__name__, str(error))

class Primitive(type):
    def __new__(metaclass, name, bases, namespace):
        return 42
class PrimitiveResult(metaclass=Primitive):
    def read(self):
        return __class__
print(PrimitiveResult)
