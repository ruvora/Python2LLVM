def factorial(value: int) -> int:
    if value <= 1:
        return 1
    return value * factorial(value - 1)


def choose_max(first: int, second: int) -> int:
    if first > second:
        return first
    return second


total: int = 0
index: int
for index in range(5, -1, -2):
    if index == 3:
        continue
    total += index
else:
    print("range complete")

remaining: int = 3
while remaining > 0:
    remaining -= 1
    if remaining == 1:
        break
else:
    print("unexpected while else")

print(factorial(6), choose_max(3, 7), total, remaining)
