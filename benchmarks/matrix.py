def checksum(dimension: int) -> int:
    left: list[int] = []
    right: list[int] = []
    row: int
    column: int
    inner: int
    for row in range(dimension):
        for column in range(dimension):
            left.append((row * 3 + column * 5) % 11)
            right.append((row * 7 + column * 2) % 13)
    result: list[int] = [0] * (dimension * dimension)
    for row in range(dimension):
        for column in range(dimension):
            entry: int = 0
            for inner in range(dimension):
                entry += left[row * dimension + inner] * right[inner * dimension + column]
            result[row * dimension + column] = entry
    total: int = 0
    for inner in range(dimension * dimension):
        total += result[inner]
    return total

count: int = int(input())
print(checksum(count))
