def change_shared(values: list[int], alias: list[int]) -> None:
    values.append(3)
    alias[0] = 9
    local: list[int] = values
    local.append(4)


first: list[int] = [1, 2]
second: list[int] = first
change_shared(first, second)
print(first)
print(second)
print(first is second)

items: list[int] = [1, 2]
value: int
for value in items:
    print(value)
    if value == 1:
        items.append(3)
