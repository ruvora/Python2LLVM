def capture(value):
    return lambda: value
cell_type = type(capture(1).__closure__[0])
empty = cell_type()
full = cell_type(3)
same = cell_type(3)
print(empty == cell_type(), empty < full, full == same, full <= same, full >= same, full != same)
print(cell_type(None).cell_contents)
try:
    print({full: 1})
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    class Invalid(cell_type):
        pass
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    cell_type(1, 2)
except TypeError as error:
    print(type(error).__name__, str(error))
try:
    cell_type(value=1)
except TypeError as error:
    print(type(error).__name__, str(error))
