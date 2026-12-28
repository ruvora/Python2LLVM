events = []
def annotation():
    global events
    events += ['annotation']
    return int
def receiver(label, value):
    global events
    events += [label]
    return value
class Receiver:
    def __getitem__(self, index):
        print('unexpected getitem')
        return 1
object = Receiver()
def work():
    unused: MissingType
    value: annotation() = 3
    receiver('attribute', object).field: annotation()
    receiver('subscript', object)[receiver('index', 1)]: annotation()
    return value
print(work(), events, work.__code__.co_varnames, work.__annotate__)
def factory():
    captured = object
    def inner():
        captured.field: MissingType
        return 1
    return inner
inner = factory()
print(inner(), inner.__code__.co_freevars)
def unbound():
    value: MissingType
    return value
try:
    unbound()
except UnboundLocalError as error:
    print(type(error).__name__, error.name)
