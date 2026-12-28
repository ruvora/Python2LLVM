"""Live CPython 3.14 reference for the native constructor/evaluator corpus.
CPython is only a separate reference process; native code never calls it.
"""
import json,sys,typing
assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
rows={}
def record(key,action):
    try: rows[key]='ok:'+repr(action())
    except Exception as error: rows[key]=type(error).__name__+':'+str(error)
for kind in (typing.TypeVar,typing.ParamSpec,typing.TypeVarTuple):
    name=kind.__name__
    for i,value in enumerate((None,12,'','T')):
        record(f'{name}.name.{i}',lambda:kind(value))
    for cov in (False,True):
        for contra in (False,True):
            for infer in (False,True):
                record(f'{name}.variance.{str(cov).lower()}.{str(contra).lower()}.{str(infer).lower()}',lambda:kind('T',covariant=cov,contravariant=contra,infer_variance=infer))
    record(f'{name}.missing',lambda:kind())
    record(f'{name}.extra',lambda:kind('T',1))
    record(f'{name}.duplicate',lambda:kind('T',name='U'))
    record(f'{name}.unknown',lambda:kind('T',unknown=None))
for i,value in enumerate((None,12,'str',[])):
    record(f'Alias.value.{i}',lambda:typing.TypeAliasType('Alias',value))
for i,params in enumerate((None,[],(1,))):
    record(f'Alias.params.{i}',lambda:typing.TypeAliasType('Alias',None,type_params=params))
for i,values in enumerate(((),('Alias',),(None,1),('Alias',None,None))):
    record(f'Alias.arguments.{i}',lambda:typing.TypeAliasType(*values))
for value in (0,int,(int,str)):
    label=repr(value);p=typing.TypeVar('T',default=value)
    for fmt in (-1,0,1,2,3,4,2147483647,2147483648,-2147483649):
        record(f'Evaluator.{label}.{fmt}',lambda:p.evaluate_default(fmt))
class C:pass
for i,module in enumerate(('__main__','builtins','changed',None,17)):
    C.__module__=module
    record(f'Type.repr.{i}',lambda:C)
    record(f'Type.format.{i}',lambda:typing.TypeVar('T',default=C).evaluate_default(4))
print(json.dumps({'Python':sys.version,'Observed':rows}))
