def target(x:
           MissingType):
    return x
try:
    target.__annotations__
except NameError as error:
    print(type(error).__name__, error.name)
    traceback = error.__traceback__
    while traceback.tb_next is not None:
        traceback = traceback.tb_next
    print(traceback.tb_frame.f_code.co_name, traceback.tb_lineno)
MissingType = int
print(target.__annotations__['x'] is int)
for format in (3, 4):
    try:
        target.__annotate__(format)
    except NotImplementedError as error:
        print(type(error).__name__, str(error))
