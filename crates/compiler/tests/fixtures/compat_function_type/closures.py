from types import FunctionType
def make():
    captured = ["original"]
    def nested(a=2):
        "nested doc"
        return captured, a, token
    return nested
original = make()
cell = type(original.__closure__[0])(["replacement"])
cells = (cell,)
g = {"token": "new global"}
f = FunctionType(original.__code__, g, "new name", (3,), cells)
print(f(), f.__closure__ is cells, f.__globals__ is g, f.__name__, f.__qualname__, f.__doc__)
cell.cell_contents = ["changed cell"]
print(f())
def no_free():
    return token
empty = ()
e = FunctionType(no_free.__code__, g, None, None, empty)
print(e.__closure__ is empty, e())
def gen(a):
    yield token + a
gen_copy = FunctionType(gen.__code__, {"token": 10})
value = gen_copy(2)
print(next(value), value.gi_code is gen_copy.__code__)
value.close()
async def coro(a):
    return token + a
coro_copy = FunctionType(coro.__code__, {"token": 20})
value = coro_copy(2)
print(value.cr_code is coro_copy.__code__)
try:
    value.send(None)
except StopIteration as error:
    print(error.value)
