def effect(label, value):
    print(label)
    return value
def first(value):
    print('first apply', value.__name__)
    return value
def second(value):
    print('second apply', value.__name__)
    return value
@effect('first eval', first)
@effect('second eval', second)
def work(x=effect('default', 5)):
    return x
print(work(), work.__qualname__)
class Base:
    pass
@effect('class first eval', first)
@effect('class second eval', second)
class Decorated(effect('base eval', Base)):
    print('class body')
    marker = effect('field', 8)
    @effect('method eval', first)
    def method(self, x=effect('method default', marker)):
        return x
print(Decorated().method(), Decorated.marker, Decorated.method.__qualname__)
def old(value):
    return value + 1
def replace(value):
    return old
@replace
def old(value):
    return value + 100
print(old(3))
