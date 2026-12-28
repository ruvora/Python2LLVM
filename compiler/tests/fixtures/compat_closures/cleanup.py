def capture_error():
    try:
        raise ValueError('temporary')
    except ValueError as error:
        def read():
            return error
        print(str(read()))
    return read
read = capture_error()
try:
    read()
except NameError as error:
    print(type(error).__name__, str(error))
try:
    print(read.__closure__[0].cell_contents)
except ValueError as error:
    print(str(error))
read.__closure__[0].cell_contents = 42
print(read())
