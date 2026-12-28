try:
    missing_global
except NameError as error:
    print(type(error).__name__, error.name, str(error))
def global_read():
    return another_missing_global
try:
    global_read()
except NameError as error:
    print(type(error).__name__, error.name, str(error))
def outer():
    def read():
        return missing_free
    try:
        read()
    except NameError as error:
        print(type(error).__name__, error.name, str(error))
    missing_free = 1
    return read
print(outer()())
def unbound():
    if False:
        local = 1
    return local
try:
    unbound()
except UnboundLocalError as error:
    print(type(error).__name__, error.name, str(error))
