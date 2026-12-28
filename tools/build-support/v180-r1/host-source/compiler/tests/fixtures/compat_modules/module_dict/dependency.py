import dependency
value = 1
snapshot = dependency.__dict__
def read():
    return value
def read_shadow():
    return __dict__
