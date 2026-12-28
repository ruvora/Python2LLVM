value = 100
def global_writer():
    global value
    value += 1
    def read():
        return value
    return read
read_global = global_writer()
print(value, read_global(), read_global.__closure__)

def outer():
    captured = 5
    def middle():
        def inner():
            nonlocal captured
            captured += 2
            return captured
        return inner
    return middle
middle = outer()
inner = middle()
print(inner(), inner(), middle.__code__.co_freevars, inner.__code__.co_freevars)

def unbound():
    if False:
        local = 10
    return local
try:
    unbound()
except UnboundLocalError as error:
    print(type(error).__name__, str(error))

def free_unbound():
    def read():
        return missing
    try:
        read()
    except NameError as error:
        print(type(error).__name__, str(error))
    missing = 1
    return read
print(free_unbound()())
