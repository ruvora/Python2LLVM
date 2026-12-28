"""Developer-only CPython 3.14 ForwardRef name-evaluation oracle."""
import json,sys,types
from annotationlib import ForwardRef,Format
def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    result={}
    ref=ForwardRef('Missing')
    result['constructor']=[type(ref).__name__,type(ref).__module__,repr(ref),ref.__forward_arg__,ref.__forward_module__,ref.__forward_is_argument__,ref.__forward_is_class__,ref.__owner__,ref.__globals__,ref.__cell__,ref.__extra_names__,hasattr(ref,'__dict__'),hasattr(ref,'__stringifier_dict__')]
    result['repr_flags']=[repr(ForwardRef('X',module='where',is_class=True)),repr(ForwardRef('X',is_argument=False))]
    a=ForwardRef('X');b=ForwardRef('X',is_argument=False)
    result['equal']=[a==b,a==ForwardRef('Y'),a==ForwardRef('X',module='where'),a==ForwardRef('X',is_class=True),a=='X']
    result['lookup']=[a.evaluate(globals={'X':1}),a.evaluate(globals={'X':1},locals={'X':2}),ForwardRef('int').evaluate() is int]
    g={'X':1};a.__globals__=g
    result['live_global']=[a.evaluate()];g['X']=2;result['live_global'].append(a.evaluate());result['live_global'].append(a.evaluate(globals={'X':3}))
    def make_cell(value):return (lambda:value).__closure__[0]
    cell=make_cell(5);a.__cell__=cell
    result['cell_priority']=[a.evaluate(globals={'X':9})];cell.cell_contents=6;result['cell_priority'].append(a.evaluate());del cell.cell_contents;result['cell_priority'].append(a.evaluate())
    missing=ForwardRef('Absent')
    result['unresolved']=[missing.evaluate(format=Format.FORWARDREF) is missing,missing.evaluate(format=Format.STRING),missing.evaluate(format=4.0)]
    try:missing.evaluate()
    except NameError as error:result['name_error']=[type(error).__name__,str(error),error.name]
    try:missing.evaluate(format=2)
    except NotImplementedError as error:result['invalid_format']=[type(error).__name__,list(error.args)]
    module=types.ModuleType('forward_ref_test');module.X=12;sys.modules[module.__name__]=module
    try:result['module_cache']=[ForwardRef('X',module=module.__name__).evaluate(),ForwardRef('X',module=module.__name__).evaluate(globals={'X':13})]
    finally:del sys.modules[module.__name__]
    r=ForwardRef('X');r.__extra_names__={'X':8};local={'X':7};result['extra_names']=[r.evaluate(globals={'X':6},locals=local),local]
    x=ForwardRef('X');y=ForwardRef('X');x.__extra_names__={};result['empty_extra_equal']=[x==y];x.__cell__={'a':cell};y.__cell__={'a':cell};result['empty_extra_equal'].append(x==y)
    cache=ForwardRef('Old');result['resolved_cache']=[cache.evaluate(format=4)];cache.__arg__='New';result['resolved_cache'] += [cache.__forward_arg__,cache.evaluate(format=4),repr(cache)]
    result['bad_constructor']={}
    for value in [42,None,[]]:
        try:ForwardRef(value)
        except Exception as error:result['bad_constructor'][repr(value)]=[type(error).__name__,str(error)]
    order=[]
    class Probe:
        def __eq__(self,other):
            order.append([other.value,other.__class__.__name__])
            return other==Format.VALUE
    result['format_order']=[ForwardRef('int').evaluate(format=Probe()) is int,order]
    class Owner:pass
    owner=Owner();owner.__globals__={'X':99}
    try:ForwardRef('X').evaluate(owner=owner)
    except NameError as error:result['noncallable_owner']=[type(error).__name__,error.name]
    module=types.ModuleType('');module.X=22;sys.modules['']=module
    owner=type('Owner',(),{'__module__':''});checks=[]
    try:
        try:ForwardRef('X').evaluate(owner=owner)
        except NameError as error:checks += [type(error).__name__,error.name]
        checks.append(ForwardRef('X',module='').evaluate())
    finally:del sys.modules['']
    class Falsy:
        def __bool__(self):return False
    cached=Falsy();cached.X=23;sys.modules['falsy_refmod']=cached
    owner=type('Owner',(),{'__module__':'falsy_refmod'})
    try:
        try:ForwardRef('X').evaluate(owner=owner)
        except NameError as error:checks += [type(error).__name__,error.name]
        checks.append(ForwardRef('X',module='falsy_refmod').evaluate())
    finally:del sys.modules['falsy_refmod']
    result['owner_module_truthiness']=checks
    return result
if __name__=='__main__':
    data=json.dumps(observations(),indent=2)+'\n'
    if len(sys.argv)>1:
        from pathlib import Path
        Path(sys.argv[1]).write_text(data,encoding='utf-8')
    else:print(data,end='')
