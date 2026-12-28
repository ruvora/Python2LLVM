g = (value for value in [1, 2])
try:
    g.send(1)
except TypeError as error:
    print(error)
print(next(g))
print(g.send(7))
try:
    next(g)
except StopIteration as error:
    print(error.args, error.value)
print(g.gi_frame is None)

def fail(value):
    if value == 2:
        raise ValueError('lazy failure')
    return value

g = (fail(value) for value in [1, 2])
print(next(g))
try:
    next(g)
except ValueError as error:
    print(error, error.__traceback__.tb_next.tb_frame.f_code.co_name)
print(g.gi_frame is None, next(g, 'closed'))

original = StopIteration('payload')
def stopped(value):
    raise original

g = (stopped(value) for value in [1])
try:
    next(g)
except RuntimeError as error:
    print(error, error.__cause__ is original, error.__context__ is original, error.__suppress_context__)
print(g.gi_frame is None)

g = (value for value in [1])
try:
    g.throw(ValueError('injected'))
except ValueError as error:
    print(error)
print(g.gi_frame is None, next(g, 'closed'))
