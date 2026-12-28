import module_helper

events = []
provided = None

class Hook:
    def __init_subclass__(cls, **keywords):
        events.append(('subclass', cls.__name__, keywords))

class Descriptor:
    def __set_name__(self, owner, name):
        events.append(('set-name', owner.__module__, name, owner.x))

class Meta(type):
    def __new__(mcs, name, bases, namespace, **keywords):
        events.append(('new', mcs.__name__, name, namespace is provided, keywords))
        return super().__new__(mcs, name, bases, namespace, **keywords)
    def __init__(cls, name, bases, namespace, **keywords):
        events.append(('init', cls.__name__, namespace is provided, keywords))
        super().__init__(name, bases, namespace, **keywords)

class Base(Hook, metaclass=Meta):
    pass

def no_prepare(*args, **keywords):
    raise RuntimeError('dynamic type must not prepare a namespace')

Meta.__prepare__ = classmethod(no_prepare)
events = []
provided = {'x': 17, 'field': Descriptor()}
Candidate = type('Candidate', (Base,), provided, token=7)
print('candidate', type(Candidate).__name__, Candidate.__module__, Candidate.x, '__module__' in provided)
print('events', events)
provided['x'] = 99
print('copy', Candidate.x, provided['x'])

class PlainMeta(type):
    pass
class PlainBase(metaclass=PlainMeta):
    pass
Inherited = type('Inherited', (PlainBase,), {})
print('inherited', type(Inherited) is PlainMeta, Inherited.__module__)

sentinel = object()
class ReturnMeta(type):
    def __new__(mcs, name, bases, namespace, **keywords):
        events.append('return-new')
        return sentinel
    def __init__(cls, *args, **keywords):
        raise RuntimeError('non-type result must not initialize')
ReturnBase = type.__new__(ReturnMeta, 'ReturnBase', (), {})
events = []
print('sentinel', type('Unused\0Name', (ReturnBase,), {}, ignored=1) is sentinel, events)

class MetaMeta(type):
    def __call__(cls, *args, **keywords):
        events.append('meta-call')
        return super().__call__(*args, **keywords)
class CallableMeta(type, metaclass=MetaMeta):
    def __new__(mcs, name, bases, namespace, **keywords):
        events.append('callable-new')
        return super().__new__(mcs, name, bases, namespace)
    def __init__(cls, *args, **keywords):
        events.append('callable-init')
CallableBase = type.__new__(CallableMeta, 'CallableBase', (), {})
events = []
ThroughType = type('ThroughType', (CallableBase,), {}, ignored=1)
print('direct-type', type(ThroughType) is CallableMeta, events)
events = []
ThroughMeta = CallableMeta('ThroughMeta', (CallableBase,), {}, ignored=1)
print('through-meta', type(ThroughMeta) is CallableMeta, events)

class Namespace(dict):
    def __getitem__(self, key):
        raise RuntimeError('raw namespace must not call getitem')
    def keys(self):
        raise RuntimeError('raw namespace must not call keys')
namespace = Namespace({'x': 42})
Raw = type('Raw', (), namespace)
print('raw', Raw.x, Raw.__module__, '__module__' in namespace)

Foreign = type('Foreign', (module_helper.ForeignBase,), {})
PlainForeign = type('PlainForeign', (module_helper.PlainBase,), {})
print('foreign', Foreign.__module__, PlainForeign.__module__, module_helper.make().__module__)
module_helper.__name__ = 'changed.helper'
Changed = type('Changed', (module_helper.ForeignBase,), {})
print('changed', Changed.__module__)
saved_name = __name__
__name__ = 17
NumberModule = type('NumberModule', (), {})
print('module-value', NumberModule.__module__, NumberModule.__dict__['__module__'])
__name__ = saved_name
