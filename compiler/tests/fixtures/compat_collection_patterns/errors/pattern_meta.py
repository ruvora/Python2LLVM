# Explicit user metaclass exercising the real _abc core; this is not abc.py.
from _abc import _abc_init, _abc_register, _abc_subclasscheck, _abc_instancecheck
class PatternMeta(type):
    def __new__(mcls,name,bases,namespace,**kwargs):
        cls=super().__new__(mcls,name,bases,namespace,**kwargs)
        _abc_init(cls)
        return cls
    def register(cls,subject):return _abc_register(cls,subject)
    def __subclasscheck__(cls,subject):return _abc_subclasscheck(cls,subject)
    def __instancecheck__(cls,subject):return _abc_instancecheck(cls,subject)
