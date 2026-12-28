import types

class C:
    pass

alias = types.GenericAlias(C, int)
instance = alias()
print(type(instance) is C, instance.__orig_class__ is alias)

class Parameter:
    __typing_subst__ = None

p = Parameter()

class Nested:
    __parameters__ = (p,)

value = types.GenericAlias(list, ([Nested(), p, p], Nested))
print(value.__parameters__ == (p,), value.__parameters__[0] is p)
print(value.__parameters__ is value.__parameters__)
bases = (alias, int)
print(types.resolve_bases(bases) == (C, int))
unchanged = (C,)
print(types.resolve_bases(unchanged) is unchanged)
C.__orig_bases__ = bases

class Child(C):
    pass

print(types.get_original_bases(C) is bases, types.get_original_bases(Child) == (C,))
