last = 'before'
lazy = ((last := i) for i in [0,1,2])
print(last)
print(next(lazy),last)
print(list(lazy),last)
empty = ((never := i) for i in [])
print(list(empty),'never' in globals())
def escaped():
    lazy = ((assigned := i) for i in [0,1,2])
    def read():
        return assigned
    return lazy,read
lazy,read = escaped()
try:
    read()
except NameError:
    print('unbound free')
print(next(lazy),read())
print(list(lazy),read(),read.__code__.co_freevars)
nested = (((combined := x+y) for y in [0,1]) for x in [0,1])
inner = list(nested)
print([list(g) for g in inner],combined)
eager_inside = ([(nested_value := x+i) for i in [0,1]] for x in [0,1])
print(list(eager_inside),nested_value)
shared = 10
def global_generator():
    global shared
    return ((shared := i) for i in [0,1])
print(list(global_generator()),shared)
def class_shadow():
    value = 42
    class Container:
        value = 'namespace'
        lazy = (value for ignored in [0])
    return list(Container.lazy)
print(class_shadow())
