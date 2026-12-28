events = []
def first(self):
    'first doc'
    return 'first'
def second(self):
    'second doc'
    return 'second'
class Tracked(property):
    def __new__(cls, *args, **kwargs):
        events.append(('new',len(args),len(kwargs)))
        return super().__new__(cls)
    def __init__(self, *args, **kwargs):
        events.append(('init',len(args),len(kwargs)))
        super().__init__(*args, **kwargs)
    def __set_name__(self, owner, name):
        events.append(('set_name',owner.__name__,name))
        super().__set_name__(owner,name)
original = Tracked(first)
original.tag = 'retain'
original.__name__ = 'manual'
replacement = original.getter(second)
print(type(original) is Tracked, type(replacement) is Tracked)
print(original.__doc__,replacement.__doc__,replacement.__name__)
print(original.__dict__,replacement.__dict__,original.__dict__ is replacement.__dict__)
class Holder:
    field = replacement
print(Holder().field,replacement.__name__,events)
old_dictionary = original.__dict__
original.__init__(second)
print(original.__dict__ is old_dictionary,original.__dict__,original.__name__,original.fget is second)
class Abstract(property):
    __isabstractmethod__ = 'class override'
print(Abstract(first).__isabstractmethod__)
class DocOverride(property):
    @property
    def __doc__(self):
        return 'override'
try:
    DocOverride(first)
except AttributeError as error:
    print(type(error).__name__,str(error))
