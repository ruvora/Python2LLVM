def mark(value):
    print('evaluated', value)
    return value

print((value := mark(3)), value)
if (value := mark(4)) == 4:
    print('condition', value)
False and (value := mark(9))
print(value)

def local():
    try:
        print(item)
    except UnboundLocalError as error:
        print(type(error).__name__, error.name)
    print((item := [1, 2]) is item)
    def captured():
        nonlocal item
        return (item := [3])
    print(captured() is item, item)
    return lambda: item

print(local()())

def global_assignment():
    global value
    return (value := 7)

print(global_assignment(), value)

class Owner:
    value = (__private := 5)
    def read(self):
        return self.__private

print(Owner.value, Owner().read())

class Object:
    wrapped = None

def cached(receiver):
    if (wrapped := receiver.wrapped) is None:
        wrapped = 'fallback'
    return wrapped

print(cached(Object()))
