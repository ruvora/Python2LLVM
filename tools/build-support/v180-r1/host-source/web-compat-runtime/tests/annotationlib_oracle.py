"""Independent developer CPython oracle for the native annotationlib source ports."""
import json,sys
from annotationlib import *
def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    events=[]
    def annotate(format,events=events):
        events.append([format,format.__class__.__name__])
        if format>2:raise NotImplementedError
        return {'x':Missing,'integer':int,'literal':'X','constant':1+2}
    def tags(values):
        return {key: ['ref',value.__forward_arg__,value.__owner__ is owner,value.__forward_is_argument__] if isinstance(value,ForwardRef) else ['type',value.__name__] if isinstance(value,type) else value for key,value in values.items()}
    out={};owner=annotate
    events.clear();out['string']=[call_annotate_function(annotate,4),events.copy()]
    events.clear();fwd=call_annotate_function(annotate,3,owner=owner);out['forward']=[tags(fwd),events.copy()]
    globals()['Missing']=12
    try:
        out['evaluate_late']=[fwd['x'].evaluate(),fwd['x'].__globals__ is globals()]
        events.clear();out['known']=[tags(call_annotate_function(annotate,3)),events.copy()]
    finally:del globals()['Missing']
    def only_value(format,events=events):
        events.append([format,format.__class__.__name__])
        if format!=1:raise NotImplementedError
        return {'x':int,'text':'X','constant':3,'ellipsis':...}
    events.clear();out['value_fallback']=[call_annotate_function(only_value,4),events.copy()]
    def custom(format):return format
    out['unknown_custom']=call_annotate_function(custom,99)
    out['format_internal']=[]
    try:call_annotate_function(custom,2)
    except Exception as e:out['format_internal']=[type(e).__name__,str(e)]
    def annotated():pass
    annotated.__annotate__=annotate
    events.clear();forward=get_annotations(annotated,format=3);owner=annotated;out['get_forward']=[tags(forward),events.copy()]
    globals()['Missing']=21
    try:
        events.clear();first=get_annotations(annotated);second=get_annotations(annotated);first['extra']=1
        out['fresh_cache']=[first is not second,'extra' not in second,'extra' not in annotated.__annotations__,tags(second),events.copy()]
    finally:del globals()['Missing']
    namespace={'__annotate_func__':annotate};out['class_namespace']=[get_annotate_from_class_namespace(namespace) is annotate];namespace['__annotate__']=None;out['class_namespace'].append(get_annotate_from_class_namespace(namespace) is None)
    out['to_string']=annotations_to_string({'integer':int,'text':'X','constant':3,'ellipsis':...})
    return out
if __name__=='__main__':
    data=json.dumps(observations(),indent=2)+'\n'
    if len(sys.argv)>1:
        from pathlib import Path
        Path(sys.argv[1]).write_text(data,encoding='utf-8')
    else:print(data,end='')
