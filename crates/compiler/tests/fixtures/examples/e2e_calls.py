def marker(value: int) -> int:
    print(value)
    return value


def combine(first: int = marker(10), second: int = marker(20)) -> int:
    return first * 100 + second


def append_default(value: int, items: list[int] = []) -> list[int]:
    items.append(value)
    return items


print(combine(second=marker(2), first=marker(1)))
print(combine())
print(append_default(1))
print(append_default(2))
print(marker(3), marker(4), sep="/", end="!\n")
