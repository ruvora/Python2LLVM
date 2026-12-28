type Generic[T: Later] = tuple[T]
t = Generic.__type_params__[0]
print(t.__name__, t.__module__, Generic.evaluate_value.__code__.co_freevars)
print(Generic.__value__.__origin__ is tuple, Generic.__value__.__args__ == (t,))
Later = str
print(t.__bound__ is str)
specialized = Generic[int]
print(specialized.__origin__ is Generic, specialized.__args__ == (int,), repr(specialized))
def outer(initial):
    current = initial
    type Local = current
    type Parametric[T] = tuple[T,current]
    def replace(value):
        nonlocal current
        current = value
    return Local,Parametric,replace
local,parametric,replace = outer(int)
replace(str)
print(local.__value__ is str, parametric.__value__.__args__[1] is str)
print(local.evaluate_value.__qualname__, parametric.evaluate_value.__qualname__)
print(local.evaluate_value.__code__.co_freevars, parametric.evaluate_value.__code__.co_freevars)
class Owner:
    type NestedAlias = Nested
    type WithParam[T] = tuple[T,Nested]
    class Nested:
        pass
print(Owner.NestedAlias.__value__ is Owner.Nested)
print(Owner.WithParam.__value__.__args__[1] is Owner.Nested)
print(Owner.NestedAlias.evaluate_value.__code__.co_freevars, Owner.WithParam.evaluate_value.__code__.co_freevars)
class Private:
    __value = int
    type __Alias[__T] = tuple[__T,__value]
    saved = __Alias
print(Private.saved.__name__, Private.saved.__type_params__[0].__name__)
print(Private.saved.__value__.__args__[0] is Private.saved.__type_params__[0], Private.saved.__value__.__args__[1] is int)
