events = []
class AbstractClassMethod(classmethod):
    __isabstractmethod__ = True
    def __init__(self, function):
        function.__isabstractmethod__ = True
        super().__init__(function)
class AbstractStaticMethod(staticmethod):
    __isabstractmethod__ = True
    def __init__(self, function):
        function.__isabstractmethod__ = True
        super().__init__(function)
class TrackedClassMethod(classmethod):
    def __get__(self, instance, owner=None):
        events.append(('get',instance is None,owner.__name__))
        return super().__get__(instance,owner)
    def __set_name__(self, owner, name):
        self.tag = name
        events.append(('set_name',owner.__name__,name))
class Holder:
    @AbstractClassMethod
    def abstract_class(cls, value):
        return cls.__name__,value
    @AbstractStaticMethod
    def abstract_static(value):
        return value+1
    @TrackedClassMethod
    def tracked(cls):
        return cls.__name__
cm = Holder.__dict__['abstract_class']
sm = Holder.__dict__['abstract_static']
tracked = Holder.__dict__['tracked']
print(type(cm) is AbstractClassMethod,type(sm) is AbstractStaticMethod,type(tracked) is TrackedClassMethod)
print(cm.__isabstractmethod__,sm.__isabstractmethod__,cm.__func__.__isabstractmethod__,sm.__func__.__isabstractmethod__)
print(Holder.abstract_class(7),Holder.abstract_static(7),Holder().abstract_class(8),Holder().abstract_static(8))
print(Holder.tracked(),Holder().tracked(),events)
print(tracked.__dict__,tracked.__dict__ is tracked.__dict__)
print(cm.__wrapped__ is cm.__func__,sm.__wrapped__ is sm.__func__)
print(sm(10))
