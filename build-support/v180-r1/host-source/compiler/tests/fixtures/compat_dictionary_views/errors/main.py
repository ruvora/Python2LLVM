d = {'a': 1, 'b': 2}
for view in (d.keys(), d.values(), d.items()):
    name = type(view).__name__
    try:
        type(view)()
    except TypeError as e:
        print(name, 'new', str(e))
    try:
        class Child(type(view)):
            pass
    except TypeError as e:
        print(name, 'subclass', str(e))
    for attribute in ('mapping', '__len__', 'other'):
        try:
            setattr(view, attribute, 10)
        except AttributeError as e:
            print(name, attribute, str(e), e.name, e.obj is view)
        try:
            delattr(view, attribute)
        except AttributeError as e:
            print(name, 'del', attribute, str(e), e.name, e.obj is view)
    try:
        view[0]
    except TypeError as e:
        print(name, 'index', str(e))
    iterator = iter(view)
    print(name, 'first', next(iterator))
    d['c'] = 3
    try:
        next(iterator)
    except RuntimeError as e:
        print(name, 'size', str(e))
    del d['c']
    try:
        next(iterator)
    except RuntimeError as e:
        print(name, 'sticky', str(e))
    empty = iter({}.keys())
    try:
        next(empty)
    except StopIteration:
        print(name, 'empty')
    print(iterator.__length_hint__())
for method in (d.keys, d.items, d.values):
    try:
        method(1)
    except TypeError as e:
        print(str(e))
    try:
        method(x=1)
    except TypeError as e:
        print(str(e))
for view in (d.keys(), d.items()):
    try:
        {view: 1}
    except TypeError as e:
        print(type(view).__name__, 'hash', str(e))
value_view = d.values()
print({value_view: 1}[value_view], value_view == d.values())
