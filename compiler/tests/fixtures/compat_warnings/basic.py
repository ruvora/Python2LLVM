import builtins
categories = [Warning, UserWarning, DeprecationWarning, PendingDeprecationWarning, SyntaxWarning, RuntimeWarning, FutureWarning, ImportWarning, UnicodeWarning, BytesWarning, ResourceWarning, EncodingWarning]
for category in categories:
    value = category('message', 17)
    print(category.__name__, category.__module__, category.__bases__[0].__name__, isinstance(value, Warning), isinstance(value, Exception), value.args, str(value), repr(value))
    print('canonical', getattr(builtins, category.__name__) is category)

def default_category(category=Warning):
    return category

def runtime_category(category=RuntimeWarning):
    return category
print('default expressions', default_category() is Warning, runtime_category() is RuntimeWarning)
class Custom(UserWarning):
    def __init__(self, value):
        super().__init__(value)
payload = [19]
value = Custom(payload)
value.extra = 'actual dict'
try:
    raise value
except Warning as caught:
    print('raised identity', caught is value, caught.args[0] is payload, caught.extra, isinstance(caught, UserWarning))
    payload.append(23)
    print('shared payload', caught.args)
print('hierarchy', [category.__name__ for category in Custom.__mro__])
