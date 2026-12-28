def walk():
    total = 0
    for item in [1, 2, 3, 4]:
        if item == 2:
            continue
        total = total + item
    else:
        print('exhausted', total)
    for item in (1, 2, 3):
        if item == 2:
            break
    else:
        print('unexpected')
    print('break', item)
    for item in '한🙂':
        print(item)
    for item in b'\x00\xff':
        print(item)
    for item in {'b': 2, 'a': 1}:
        print(item)
    for item in []:
        print('unexpected')
    else:
        print('empty')
walk()
