class Example:
    def method(self, __value):
        def read(__increment=2):
            nonlocal __value
            __value += __increment
            return __value
        return read
read = Example().method(10)
print(read(), read(_Example__increment=5), read.__qualname__)
print(read.__code__.co_freevars, Example.method.__code__.co_cellvars)
print(read.__closure__[0].cell_contents)

class Global:
    global exported
    exported = 55
print(exported)

class Aliased:
    def method(self):
        _Aliased__value = 8
        def read():
            nonlocal __value
            __value += 1
            return __value
        return read
read = Aliased().method()
print(read(), read.__code__.co_freevars)
