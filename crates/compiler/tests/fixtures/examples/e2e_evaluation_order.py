def mark(value: int) -> int:
    print(value)
    return value


def flag() -> bool:
    print("flag")
    return True


print(mark(3) < mark(2) < mark(1))
print(mark(1) < mark(2) < mark(3))
print(False and flag())
print(True or flag())
print(True and flag())
