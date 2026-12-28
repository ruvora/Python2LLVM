class Index:
    def __index__(self):
        print('index called')
        return -(2**145 + 321)


class IntOnly:
    def __int__(self):
        return 3


print(hex(0), hex(-17), hex(True), hex(2**130 + 15))
print(hex(Index()))
for action in [lambda: hex(), lambda: hex(1, 2), lambda: hex(number=3), lambda: hex(IntOnly())]:
    try:
        action()
    except TypeError as error:
        print(str(error))
