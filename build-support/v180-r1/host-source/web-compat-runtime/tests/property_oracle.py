import json
trace=[]
def f(self):'F';trace.append('get');return self.stored
def g(self):'G';trace.append('second');return 42
def setter(self,value):trace.append('set');self.stored=value;return 999
def deleter(self):
 trace.append('delete');del self.stored;return 999
p=property(f)
r={'doc':p.__doc__,'name':p.__name__}
p.__doc__='manual';p.__name__='chosen'
q=p.getter(g);s=p.setter(None)
r['copies']={'getter_new':q is not p,'getter_doc':repr(q.__doc__),'getter_name':repr(q.__name__),'setter_none_keeps_getter':s.fget is f,'setter_doc':repr(s.__doc__)}
class C:pass
empty=property();empty.__set_name__(C,'x')
cases={'get':lambda:empty.__get__(C(),C),'set':lambda:empty.__set__(C(),1),'delete':lambda:empty.__delete__(C()),'readonly':lambda:setattr(p,'fget',None)}
r['errors']={}
for name,case in cases.items():
 try:case()
 except Exception as error:r['errors'][name]=[type(error).__name__,str(error)]
r['identity']={'kind':type(p) is property,'class':type(p).__name__,'class_get':p.__get__(None,C) is p}
r['abstract']=p.__isabstractmethod__ is False
full=property(f,setter,deleter);full.__set_name__(C,'x');C.x=full;instance=C();instance.stored=1
before=instance.x==1;instance.x=2;ignored_set=full.__set__(instance,3) is None;after=instance.x==3;ignored_delete=full.__delete__(instance) is None
r['access']={'before':before,'after':after,'setter_result_ignored':ignored_set,'deleter_result_ignored':ignored_delete,'deleted':not hasattr(instance,'stored'),'trace':trace}
try:empty.__get__(instance,C)
except AttributeError as error:r['error_context']={'direct_name_none':error.name is None,'direct_obj_none':error.obj is None}
C.empty=empty
try:instance.empty
except AttributeError as error:r['error_context'].update(attribute_name=error.name=='empty',attribute_obj=error.obj is instance)
print(json.dumps(r,sort_keys=True))
