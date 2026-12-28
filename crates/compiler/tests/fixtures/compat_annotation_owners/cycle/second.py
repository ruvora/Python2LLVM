import first
a = first.__annotations__
b = first.__annotations__
print('partial', list(a), a is b, '__annotations__' in first.__dict__)
