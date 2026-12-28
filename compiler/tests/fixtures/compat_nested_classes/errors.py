def outer():
    value = 'old'
    try:
        class Unbound:
            print(missing)
        missing = 1
    except NameError as error:
        print(type(error).__name__, error.name)
    class Cleared:
        nonlocal value
        try:
            raise ValueError('cleanup')
        except ValueError as value:
            print(type(value).__name__)
        def read(self):
            return value
    try:
        Cleared().read()
    except NameError as error:
        print(type(error).__name__, error.name)
    value = 'restored'
    class Removed:
        nonlocal value
        del value
    try:
        print(value)
    except UnboundLocalError as error:
        print(type(error).__name__, error.name)

outer()
