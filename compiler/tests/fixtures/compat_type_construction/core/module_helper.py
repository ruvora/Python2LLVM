class ForeignMeta(type):
    def __new__(mcs, name, bases, namespace, **keywords):
        return super().__new__(mcs, name, bases, namespace, **keywords)

class ForeignBase(metaclass=ForeignMeta):
    pass

class PlainMeta(type):
    pass

class PlainBase(metaclass=PlainMeta):
    pass

def make():
    return type('FromFunction', (), {})
