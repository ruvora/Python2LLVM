"""Developer-only CPython 3.14.8 Unicode translation reference; never runtime input."""
import hashlib,json,pathlib,sys,urllib.request
assert sys.version_info[:3]==(3,14,8),sys.version
directory=pathlib.Path.cwd()/'target/compat-modules/unicode-translation-reference'
directory.mkdir(parents=True,exist_ok=True)
url='https://raw.githubusercontent.com/python/cpython/v3.14.8/Objects/unicodeobject.c'
reference=urllib.request.urlopen(url).read()
(directory/'unicodeobject.c').write_bytes(reference)
events=[];rows=[]
def record(name,fn,**inputs):
    events.clear()
    try:
        value=fn()
        result={'dict_entries':[[encode(key),encode(value)]for key,value in value.items()]} if type(value)is dict else {'value':value}
    except Exception as error:result={'error':type(error).__name__,'message':str(error)}
    rows.append({'case':name,**inputs,**result,'events':list(events)})

def encode(value):
    if value is None:return {'kind':'none'}
    if type(value)is bool:return {'kind':'bool','value':value}
    if type(value)is int:return {'kind':'int','value':str(value)}
    if type(value)is str:return {'kind':'str','value':value}
    if type(value)is float:return {'kind':'float','value':value}
    if type(value)is bytes:return {'kind':'bytes','value':list(value)}
    if type(value)in(list,tuple):return {'kind':'list' if type(value)is list else 'tuple','value':[encode(item)for item in value]}
    if type(value)is dict:return {'kind':'dict','value':[[encode(key),encode(value)]for key,value in value.items()]}
    raise AssertionError(type(value))

tables=[{}, {97:None}, {97:98}, {97:'Z'}, {97:'XY'}, {97:''}, {97:'한'}, {97:0x1f680}, {97:True}, {97:1.5}, {97:-1}, {97:0x110000}, {97:10**100}]
class Mapping:
    def __init__(self,table,missing='KeyError'):self.table=table;self.missing=missing
    def __getitem__(self,key):
        events.append(key)
        if key not in self.table:
            if self.missing=='IndexError':raise IndexError('missing')
            if self.missing=='LookupError':raise LookupError('missing')
            if self.missing=='AttributeError':raise AttributeError('callback')
            if self.missing=='ValueError':raise ValueError('callback')
            raise KeyError(key)
        return self.table[key]
for text in ['', 'aba', 'ababa', 'aaab', '한a한', 'a한a', '🚀a🚀']:
    for number,table in enumerate(tables):
        for missing in ['KeyError','IndexError','LookupError','AttributeError','ValueError']:
            record(f'translate-{len(rows)}',lambda text=text,table=table,missing=missing:text.translate(Mapping(table,missing)),operation='translate',text=text,table=[[key,encode(value)]for key,value in table.items()],missing=missing)
for value in [None,42,[],(),b'abc','abc']:
    record(f'nonmapping-{len(rows)}',lambda value=value:'a'.translate(value),operation='nonmapping',table=encode(value))
class Changing:
    def __getitem__(self,key):
        events.append(key)
        if len(events)==1:return 'XY'
        return 'Z'
record('changing-ascii-relookup',lambda:'aba'.translate(Changing()),operation='changing',text='aba')
class ChangingDelete:
    def __getitem__(self,key):
        events.append(key)
        if key==97:return None
        return 'Z'
record('slow-deletion-lookahead',lambda:'한ab'.translate(ChangingDelete()),operation='delete-lookahead',text='한ab')
class D(dict):
    def items(self):raise AssertionError('items override called')
    def __iter__(self):raise AssertionError('iteration override called')
record('maketrans-dict-subclass',lambda:str.maketrans(D(a='b')))
for args in [(),(42,),({},),({'a':None,97: 'x',True: 'y'},),({'aa':1},),({1.0:'x'},),('a','b'),('aa','bc','a'),('a',''),(42,'a'),('a',None),('a','b',None),('a','b','c','d')]:
    record(f'maketrans-{len(rows)}',lambda args=args:str.maketrans(*args),operation='maketrans-reference',args=encode(args))
record('maketrans-keyword',lambda:str.maketrans(x={}))
record('translate-keyword',lambda:'a'.translate(table={}))
record('static-metadata',lambda:[type(str.__dict__['maketrans']).__name__,type(str.maketrans).__name__,str.maketrans is ''.maketrans,str.maketrans.__self__,str.maketrans.__module__,str.maketrans.__qualname__,type(str.translate).__name__,str.translate is str.__dict__['translate']])
result={'reference':sys.version,'upstream_url':url,'upstream_sha256':hashlib.sha256(reference).hexdigest(),'runtime_python_dependency':False,'cases':rows}
output=pathlib.Path(sys.argv[1]) if len(sys.argv)>1 else directory/'cpython314.json'
output.write_text(json.dumps(result,indent=2,ensure_ascii=True)+'\n',encoding='utf-8')
print(json.dumps({'rows':len(rows),'reference_sha256':hashlib.sha256(reference).hexdigest(),'oracle_sha256':hashlib.sha256(output.read_bytes()).hexdigest()}))
