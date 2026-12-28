class Descriptor:
    def __set_name__(self, owner, name):
        self.name = name
        print('set_name', owner.__name__, name)
    def __get__(self, instance, owner):
        if instance:
            return instance.saved + 10
        return owner.tag
    def __set__(self, instance, value):
        print('set', self.name, value)
        instance.saved = value
class Owner:
    tag = 80
    field = Descriptor()
    def __init__(self, value):
        self.field = value
print(Owner.field)
item = Owner(5)
print(item.field, item.saved)
item.field = 7
print(item.field)
