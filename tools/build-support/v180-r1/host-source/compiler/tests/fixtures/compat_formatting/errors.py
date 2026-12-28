class Bad:
    def __format__(self, spec):
        return 1
    def __str__(self):
        return 2
    def __repr__(self):
        return 3

try:
    print(f'{Bad()}')
except TypeError as error:
    print(error)
try:
    print(f'{Bad()!s}')
except TypeError as error:
    print(error)
try:
    print(f'{Bad()!r}')
except TypeError as error:
    print(error)
try:
    print(f'{"string":+s}')
except ValueError as error:
    print(error)
try:
    print(f'{[]:s}')
except TypeError as error:
    print(error)
try:
    print(f'{17:.2d}')
except ValueError as error:
    print(error)
