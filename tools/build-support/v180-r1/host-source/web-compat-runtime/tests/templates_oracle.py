"""Independent pinned CPython 3.14 template value observations."""
from string.templatelib import Template as T, Interpolation as I
import json
i=I(12,'x','r','>3')
t=T('a','b',i,i,'cd')
e=T()
other_empty=T()
j=t+e
errors={}
cases={
    'template_int':lambda:T(4),
    'interpolation_missing':lambda:I(),
    'expression_int':lambda:I(1,2),
    'expression_none':lambda:I(1,None),
    'conversion_int':lambda:I(1,'x',2),
    'bad_conversion':lambda:I(1,'x','bad'),
    'format_int':lambda:I(1,'x',None,2),
    'too_many':lambda:I(1,'x',None,'',9),
    'template_keyword':lambda:T(x='a'),
    'readonly':lambda:setattr(t,'strings',None),
    'subclass':lambda:type('Sub',(T,),{}),
    'length':lambda:len(t),
    'concat_str':lambda:t+'x',
    'interpolation_iter':lambda:iter(i),
    'iterator_constructor':lambda:type(iter(t))(),
}
for name,case in cases.items():
    try:case()
    except Exception as error:errors[name]=[type(error).__name__,str(error)]
result={
 'empty':{'strings':e.strings,'iter':len(list(e)),'truth':bool(e)},
 'template':{'strings':t.strings,'repr':repr(t),'iter':[repr(x) for x in t]},
 'interpolation':{'value':12,'expression':repr(i.expression),'conversion':repr(i.conversion),'format_spec':repr(i.format_spec)},
 'identity':{'strings_same':t.strings is t.strings,'interpolations_same':t.interpolations is t.interpolations,'values_fresh':t.values is not t.values,'empty_values_same':e.values is e.values,'empty_interpolations_shared':e.interpolations is other_empty.interpolations,'empty_values_alias_interpolations':e.values is e.interpolations,'concat_new':j is not t,'interpolation_alias':j.interpolations[0] is i},
 'class':{'template_module':repr(T.__module__),'template_name':T.__name__,'interpolation_name':I.__name__,'iterator_name':type(iter(t)).__name__,'match_args':repr(I.__match_args__)},
 'errors':errors,
}
print(json.dumps(result,ensure_ascii=False,sort_keys=True))
