from collections.abc import Callable


def increment(value: int) -> int:
    return value + 1


def apply(function: Callable[[int], int], value: int) -> int:
    return function(value)


def make_reader() -> Callable[[], int]:
    value: int = 1
    reader: Callable[[], int] = lambda: value
    value = 2
    return reader


def capture_parameter(value: int) -> Callable[[], int]:
    return lambda: value


function: Callable[[int], int] = increment
print(function(6), apply(function, 8), function is increment)
reader: Callable[[], int] = make_reader()
print(reader(), make_reader()(), capture_parameter(9)())

global_value: int = 10
global_reader: Callable[[], int] = lambda: global_value
global_value = 11
print(global_reader())

factory: Callable[[int], Callable[[], int]] = lambda value: lambda: value
kept: Callable[[], int] = factory(12)
print(kept())
