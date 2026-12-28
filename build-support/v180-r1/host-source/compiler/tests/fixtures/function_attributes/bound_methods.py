class C:
    def method(self):
        "method docs"
        return 3
C.method.flag = 42
receiver = C()
method = receiver.method
print(method.flag, method.__dict__ is C.method.__dict__, method.__func__ is C.method)
print(method.__self__ is receiver, method.__self__.__class__ is C, method.__name__, method.__doc__, method())
method.__dict__['via_method'] = 4
print(C.method.via_method)
class Output:
    output = print
print(Output().output is print, type(print).__name__, getattr(print, '__dict__', None))
