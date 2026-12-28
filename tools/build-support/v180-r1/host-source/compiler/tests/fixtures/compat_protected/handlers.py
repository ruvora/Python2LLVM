class Custom(ValueError):
    pass

def run():
    try:
        raise Custom('bad')
    except (KeyError, Custom) as error:
        print(type(error).__name__, str(error), error.args)
    else:
        print('unexpected')
    finally:
        print('finally')
    try:
        print(error)
    except UnboundLocalError:
        print('cleared-local')
    try:
        values = [1]
        print(values[3])
    except LookupError as error:
        print(type(error).__name__, str(error))
    try:
        mapping = {'a': 1}
        print(mapping['missing'])
    except KeyError as error:
        print(error.args, str(error))
    try:
        print('normal')
    except ValueError:
        print('unexpected')
    else:
        print('else')
run()
