try:
    super()
except RuntimeError as error:
    print(type(error).__name__, str(error))
def missing(self):
    return super()
try:
    missing(1)
except RuntimeError as error:
    print(type(error).__name__, str(error))
class Base:
    pass
class Child(Base):
    def local_class(self):
        __class__ = Child
        return super()
    def cleared(self):
        try:
            raise ValueError('cleared')
        except ValueError as self:
            pass
        return super()
    def nested(self):
        def inner():
            return super()
        return inner()
child = Child()
for method in (child.local_class, child.cleared, child.nested):
    try:
        method()
    except RuntimeError as error:
        print(type(error).__name__, str(error))
try:
    super(1, child)
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    super(Child, Base())
except TypeError as error:
    print(type(error).__name__, str(error))
