class Root:
    def value(self):
        return 1
    @classmethod
    def label(cls):
        return cls.__name__
    @staticmethod
    def plus(value):
        return value + 1
class Left(Root):
    def value(self):
        return super().value() + 10
class Right(Root):
    def value(self):
        return super().value() + 100
class Leaf(Left, Right):
    def value(self):
        return super().value() + 1000
    @classmethod
    def label(cls):
        return super().label() + ':' + cls.__name__
    @staticmethod
    def explicit(value):
        return super(Leaf, Leaf).plus(value)
leaf = Leaf()
print(leaf.value(), super(Leaf, leaf).value(), super(Left, leaf).value())
print(Leaf.label(), leaf.label(), Leaf.plus(3), Leaf.explicit(5))
parent = super(Leaf, leaf)
print(type(parent).__name__, parent.__thisclass__ is Leaf, parent.__self__ is leaf, parent.__self_class__ is Leaf)
unbound = super(Leaf)
print(unbound.__thisclass__ is Leaf, unbound.__self__, unbound.__self_class__)
Leaf.parent = unbound
print(leaf.parent.value(), leaf.parent.__self__ is leaf)

class Descriptor:
    def __get__(self, instance, owner):
        print('descriptor', instance is None, owner is Child)
        return 7
class Base:
    field = Descriptor()
class Child(Base):
    def read(self):
        return super().field
print(Child().read(), super(Child, Child).field)

class Meta(type):
    def __new__(metaclass, name, bases, namespace):
        return super().__new__(metaclass, name, bases, namespace)
class Constructed(metaclass=Meta):
    def owner(self):
        return __class__
print(type(Constructed) is Meta, Constructed().owner() is Constructed)
wrapper = classmethod(Root.value)
print(type(wrapper).__name__, wrapper.__func__ is Root.value, wrapper.__wrapped__ is Root.value)
