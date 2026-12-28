def outer(value):
    def inner[T: value](argument=value)->T:
        return T,argument,value
    return inner
inner = outer(str)
print(inner.__qualname__, inner.__type_params__[0].evaluate_bound.__qualname__)
print(inner.__code__.co_freevars, inner.__type_params__[0].evaluate_bound.__code__.co_freevars)
print(inner.__type_params__[0].__bound__ is str, inner()[0] is inner.__type_params__[0], inner()[1:] == (str,str))
class Holder:
    Limit = int
    def method[T: Limit](self, value:Limit=Limit)->T:
        return T,value
print(Holder.method.__qualname__, Holder.method.__type_params__[0].__bound__ is int)
print(Holder.method.__annotations__['value'] is int, Holder.method.__annotations__['return'] is Holder.method.__type_params__[0])
print(Holder().method() == (Holder.method.__type_params__[0],int))
def generator[T]():
    yield T
print(next(generator()) is generator.__type_params__[0])
async def coroutine[T]():
    return T
running = coroutine()
try:
    running.send(None)
except StopIteration as stopped:
    print(stopped.value is coroutine.__type_params__[0])
