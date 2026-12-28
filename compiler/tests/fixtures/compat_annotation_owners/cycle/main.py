import first
print('finished', list(first.__annotations__), first.__annotations__ is first.__annotations__)
print(first.__annotations__['before'] is int, first.__annotations__['after'] is str)
