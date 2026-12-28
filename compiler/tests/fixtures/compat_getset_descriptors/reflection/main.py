from types import GetSetDescriptorType
d = {'x': 1}
for view in (d.keys(), d.values(), d.items()):
    owner = type(view)
    descriptor = owner.mapping
    print(type(descriptor).__name__, type(descriptor).__module__, isinstance(descriptor, GetSetDescriptorType))
    print(descriptor is owner.__dict__['mapping'], descriptor.__objclass__ is owner)
    print(descriptor.__name__, descriptor.__qualname__, descriptor.__doc__)
    print(repr(descriptor), str(descriptor), descriptor.__repr__())
    print(descriptor.__get__(None, owner) is descriptor, descriptor.__get__(None, []) is descriptor)
    a = descriptor.__get__(view)
    b = descriptor.__get__(view, 123)
    c = type(descriptor).__get__(descriptor, view, [])
    print(type(a).__name__, a is b, a['x'], b['x'], c['x'])
    d['x'] += 1
    print(a['x'], view.mapping['x'])
    print(type(type(descriptor).__get__).__name__, type(type(descriptor).__set__).__name__, type(type(descriptor).__delete__).__name__)
print(type(d.keys()).mapping is not type(d.items()).mapping)
