value = 7
class Base:
    "base doc"
    value = 11
    def __init__(self, x=3):
        self.x = x
    def total(self, extra=2):
        return self.x + extra + value
    def read_name(self):
        return value
class Child(Base):
    value = 19
    def total(self, extra=4):
        return Base.total(self, extra) + 10
item = Child(5)
print(item.x, item.total(), Child.value, Base.value, item.read_name())
bound = item.total
print(bound(extra=1), Base.total(item, 3), Base.__doc__, Child.__doc__, Base.total.__qualname__)
item.x = 20
print(item.total())
value = 40
print(item.read_name())
class Lookup:
    value = value + 1
    same = value + 1
    def read(self):
        return value
print(Lookup.value, Lookup.same, Lookup().read())
