class Base:
    def __call__(self):
        return 42


class Inherited(Base):
    pass


class Disabled:
    __call__ = None


class NoSlot:
    def __getattr__(self, name):
        raise RuntimeError('callable reads the type slot')


class Descriptor:
    def __get__(self, instance, owner):
        raise RuntimeError('callable does not bind a descriptor')


class DescriptorSlot:
    __call__ = Descriptor()


class CallableInt(int):
    def __call__(self):
        return int(self)


class CallableStr(str):
    def __call__(self):
        return str(self)


instance = NoSlot()
instance.__call__ = lambda: 1
print(callable(None), callable(1), callable(instance), callable(Base))
print(callable(Inherited()), callable(Disabled()), callable(DescriptorSlot()))
print(callable(CallableInt(3)), callable(CallableStr('a')))
print(callable(Inherited().__call__), callable(int.__add__), callable(staticmethod(42)))
print(callable(classmethod(lambda cls: None)), callable(len), callable(list[int]))

for action in [lambda: callable(), lambda: callable(1, 2), lambda: callable(obj=1)]:
    try:
        action()
    except TypeError as error:
        print(str(error))
