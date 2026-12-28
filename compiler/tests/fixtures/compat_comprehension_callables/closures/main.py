i='global'
functions=[lambda:i for i in [1,2]]
print(i,[f()for f in functions],functions[0].__qualname__,functions[0].__code__.co_freevars,functions[0].__code__.co_flags)
print(functions[0].__closure__[0]is functions[1].__closure__[0])
def outer():
    i='saved'
    value=17
    def before():return i
    functions=[lambda:(i,value)for i in [1,2]]
    defaults=[lambda i=i:i for i in [3,4]]
    return functions,defaults,before,i
functions,defaults,before,saved=outer()
print([f()for f in functions],[f()for f in defaults],before(),saved)
print(functions[0].__qualname__,functions[0].__code__.co_freevars,functions[0].__code__.co_flags)
print(functions[0].__closure__[0]is before.__closure__[0])
print(outer.__code__.co_varnames,outer.__code__.co_cellvars)
nested=[[lambda:(i,j)for j in [3,4]]for i in [1,2]]
print([[f()for f in group]for group in nested])
print(nested[0][0].__closure__[0]is nested[1][0].__closure__[0],nested[0][0].__closure__[1]is nested[1][0].__closure__[1])
lookup={i:lambda:i for i in [5,6]}
print(lookup[5](),lookup[6]())
unique={lambda:i for i in [7,8]}
print({f()for f in unique}=={8})
escaped=[]
def remember(f):escaped.append(f)
def interrupted():
    i='outside'
    try:
        [(remember(lambda:i),1/(2-i))for i in [1,2,3]]
    except ZeroDivisionError:
        return i
print(interrupted(),[f()for f in escaped])
print([(lambda value:value)(i)for i in [11,12]])
print([i for i in [1,2]if (lambda value:value==2)(i)])
