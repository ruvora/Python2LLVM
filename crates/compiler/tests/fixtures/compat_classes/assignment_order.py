class Box:
    pass
box = Box()
def value():
    print('RHS')
    return 9
def receiver():
    print('LHS')
    return box
receiver().left = receiver().right = value()
print(box.left, box.right)
if True:
    def conditional(value):
        return value + 1
    class Conditional:
        flag = 4
        if True:
            def method(self, value=flag):
                return conditional(value)
print(Conditional().method())
