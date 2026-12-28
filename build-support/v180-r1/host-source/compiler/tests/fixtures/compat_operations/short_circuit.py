class Truth:
    def __init__(self, name, flag):
        self.name = name
        self.flag = flag
    def __bool__(self):
        print('bool', self.name, self.flag)
        return self.flag

class Compare:
    def __init__(self, name, flag):
        self.name = name
        self.flag = flag
    def __lt__(self, other):
        print('compare', self.name, other.name)
        return Truth('comparison', self.flag)

def right(name):
    print('right', name)
    return Compare(name, True)

a = Truth('a', False)
b = Truth('b', True)
print('value')
value = a and b
print(value.name)
print('not-value', not (a and b))
if a and b:
    print('unexpected')
else:
    print('if-false')
print('conditional', 1 if a or b else 2)
left = Compare('left', False)
print('condition-chain')
if left < right('middle') < right('last'):
    print('unexpected')
print('value-chain')
value = left < right('middle') < right('last')
if value:
    print('unexpected')
print('not-chain', not (left < right('middle') < right('last')))
