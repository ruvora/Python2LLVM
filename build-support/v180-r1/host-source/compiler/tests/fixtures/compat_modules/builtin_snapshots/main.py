def original():
    return len([])
def replacement(value):
    return 99
__builtins__ = {'len': replacement}
def newer():
    return len([])
class Newer:
    width = len([])
    def length(self):
        return len([])
print(original(), newer(), len([]), Newer.width, Newer().length())
def other(value):
    return 77
__builtins__['len'] = other
print(original(), newer(), Newer().length(), len([]))
