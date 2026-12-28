class __Vault:
    __seed = 6
    def __init__(self, __value=__seed):
        self.__value = __value
    def value(self, __offset=1):
        return self.__value + __offset
    class __Inner:
        token = 9
        def name(self):
            return 'inner'
item = __Vault()
print(item.value(_Vault__offset=3), item._Vault__value, __Vault._Vault__seed)
print(__Vault._Vault__Inner.token, __Vault._Vault__Inner.name.__qualname__)
class ___:
    __value = 4
    def read(self):
        return self.__value
print(___.__value, ___().read())
