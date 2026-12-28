def compute():
    index = 0
    total = 0
    while index < 8:
        index = index + 1
        if index == 3:
            continue
        if index == 6:
            break
        total = total + index
    else:
        print('unexpected')
    print(index, total)
    while index < 8:
        index = index + 1
    else:
        print('natural', index)
    while True:
        while False:
            print('unexpected')
        else:
            print('inner-else')
            break
    else:
        print('unexpected')
    return total

print(compute())
index = 0
while index < 2:
    class Example:
        def read(self, default=index):
            return default
    index = index + 1
print(Example().read())
