def identity(value):
    return value
def keyword_factory():
    captured = 3
    def inner():
        return identity(value=captured)
    return inner
read = keyword_factory()
print(read(), read.__code__.co_freevars)
print(identity(value=lambda: 42)())
class Manager:
    def __enter__(self):
        return 42
    def __exit__(self, kind, value, traceback):
        return False
def with_factory():
    manager = Manager()
    def inner():
        with manager as value:
            return value
    return inner
read = with_factory()
print(read(), read.__code__.co_freevars, read.__code__.co_varnames)
def metadata_order():
    result = identity(value=local)
    local = 4
    return result
print(metadata_order.__code__.co_varnames)
