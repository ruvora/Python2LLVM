def message():
    print('message evaluated')
    return 'details'

assert True, message()
try:
    assert False, message()
except AssertionError as error:
    print(type(error).__name__, error.args, str(error))
try:
    assert []
except AssertionError as error:
    print(error.args, str(error) == '')

class Condition:
    def __bool__(self):
        print('bool once')
        return False

class Message:
    def __str__(self):
        print('message converted')
        return 'object message'

value = Message()
try:
    try:
        assert Condition(), value
    finally:
        print('cleanup')
except AssertionError as error:
    print(error.args[0] is value)
    print(str(error))

SavedAssertion = AssertionError
AssertionError = ValueError
try:
    assert False, 'canonical'
except SavedAssertion as error:
    print(type(error).__name__, error)

try:
    raise ValueError('context')
except ValueError as original:
    try:
        assert False, 'nested'
    except SavedAssertion as error:
        print(error.__context__ is original)
