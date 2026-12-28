from types import GetSetDescriptorType
view = {}.keys()
descriptor = type(view).mapping
def report(call):
    try:
        call()
    except (TypeError, AttributeError) as e:
        print(type(e).__name__, str(e), getattr(e, 'name', None), getattr(e, 'obj', None) is descriptor)
for call in (
    lambda: descriptor.__get__(None),
    lambda: descriptor.__get__(None, None),
    lambda: descriptor.__get__({}),
    lambda: descriptor.__get__({}.values()),
    lambda: descriptor.__get__(10),
    lambda: descriptor.__set__(None, 1),
    lambda: descriptor.__delete__(None),
    lambda: descriptor.__set__(view, 1),
    lambda: descriptor.__delete__(view),
    lambda: GetSetDescriptorType(),
):
    report(call)
for name in ('__name__', '__objclass__', '__doc__', '__qualname__', 'other'):
    report(lambda: setattr(descriptor, name, 1))
    report(lambda: delattr(descriptor, name))
report(lambda: setattr(descriptor, '__class__', 1))
report(lambda: setattr(descriptor, '__class__', object))
report(lambda: delattr(descriptor, '__class__'))
try:
    class Child(GetSetDescriptorType):
        pass
except TypeError as e:
    print(type(e).__name__, str(e))
class Misplaced:
    mapping = descriptor
report(lambda: Misplaced().mapping)
report(lambda: setattr(Misplaced(), 'mapping', 1))
report(lambda: delattr(Misplaced(), 'mapping'))
