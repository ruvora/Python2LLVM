value='global'
class Container:
    value='namespace'
    __i='private outside'
    functions=[lambda:(__i,value)for __i in [1,2]]
    owners=[lambda:__class__ for ignored in [1,2]]
print([f()for f in Container.functions],Container._Container__i)
print(Container.functions[0].__qualname__,Container.functions[0].__code__.co_freevars,Container.functions[0].__code__.co_flags)
print([f()is Container for f in Container.owners])

def enclosing():
    value=42
    class Inner:
        value='namespace'
        functions=[lambda:value for ignored in [1,2]]
        generators=[(value for unused in [0])for ignored in [1,2]]
    return Inner
Inner=enclosing()
print([f()for f in Inner.functions],[list(g)for g in Inner.generators])
class Method:
    def functions(self):
        return [lambda:__class__ for ignored in [1,2]]
print([f()is Method for f in Method().functions()])
