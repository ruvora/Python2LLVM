"""CPython 3.14 primary-reference Unicode percent-format differential."""
import argparse,hashlib,json,os,subprocess,sys
from pathlib import Path
from datetime import datetime,timezone
sys.stdout.reconfigure(encoding='utf8')
ROOT=Path(__file__).resolve().parents[2]
FIXTURES=Path(__file__).with_name('fixtures')

def val(raw):
    if isinstance(raw,list):return [val(v)for v in raw]
    if isinstance(raw,dict):
        if 'int'in raw:return int(raw['int'])
        if 'float'in raw:return float(raw['float'])
        if 'bytes'in raw:return bytes(raw['bytes'])
        if 'dict'in raw:return {val(k):val(v)for k,v in raw['dict']}
        return tuple(val(v)for v in raw['tuple'])
    return raw

def observe(case):
    try:
        result=case['fmt']%val(case['args'])
        # Rust's Unicode scalar representation cannot deserialize a lone
        # surrogate. Keep its actual CP result as codepoints, not replacement.
        if any(0xd800<=ord(c)<=0xdfff for c in result):return {'unicode_codepoints':list(map(ord,result))}
        return {'ok':result}
    except BaseException as e:return {'error':type(e).__name__,'message':str(e)}

def cases():
    result=[]
    def add(fmt,args,boundary=False):result.append(dict(fmt=fmt,args=args,**({'boundary':True}if boundary else{})))
    integers=[0,1,-1,True,False,17,-97,{'int':str(10**90+123)}]
    for kind in 'diuoxX':
        for flags in ('','+',' ','-','#','0','+#0','-0',' +'):
            for precision in ('','.0','.4'):
                for n in integers:add('%'+flags+'12'+precision+kind,n)
    for kind in 'eEfFgG':
        for flags in ('','+',' ','-','#','0','+#0','-0'):
            for precision in ('','.0','.3'):
                for n in [0,-17,{'float':'-0.0'},{'float':'1.23456789'},{'float':'1e-08'},{'float':'1e20'},{'float':'inf'},{'float':'-inf'},{'float':'nan'}]:
                    add('%'+flags+'14'+precision+kind,n)
    for kind in 'sra':
        for spec in ('','10','-10','010','+10','#10','.0','.3','12.4'):
            for n in ['abc','한🙂é',None,True,[1,'x'],{'tuple':[1,2]},{'dict':[['x',1]]},{'bytes':[0,255]}]:add('%'+spec+kind,n)
    for kind in 'cdiuoxXefg':
        for n in [None,'abc','',{'bytes':[65]},[],{'tuple':[]},{'dict':[]},{'float':'inf'},{'float':'nan'},{'float':'1.9'}]:add('%'+kind,n)
    for n in [0,65,0x10ffff,-1,0x110000,'é','🙂','xy',True]:
        for spec in ('','10','-10','010','.0','.5'):add('%'+spec+'c',n)
    for fmt in ('','plain','%%','%','%q','%é','😀%q','%١s','%(','%(x','%(x)','%(x)q','%3%','%..s','%ls','%lls','%*','%.*'):
        for n in [1,'x',[],{'bytes':[]},{'tuple':[]},{'tuple':[1,2]},{'dict':[['x','value']]}]:add(fmt,n)
    for fmt in ('%*s','%.*s','%*.*s','%*d','%.*f','%*q'):
        for args in ([5,'abc'],[-5,'abc'],[True,'abc'],[1.2,'abc'],[2,2,'abc'],[2,-1,'abc'],[{'int':str(2**100)},'abc'],[3,{'float':'1.25'}]):add(fmt,{'tuple':args})
    for fmt in ('%(x)s','%(x)s %(y)d','%(x)s %s','%s %(x)s','%(x)*s','%(x).s','%((x))s','%()s','%(missing)s','%(x)999999999999999999999s'):
        for n in [{'dict':[['x','abc'],['y',7],['(x)','nested'],['','empty']]},[],{'bytes':[]},'s',{'tuple':[1]}]:add(fmt,n)
    for fmt in ('%999999999999999999999s','%.999999999999999999999s'):
        add(fmt,'a')
    add('%c',0xd800,True)
    # Avoid allocating the large valid width in the oracle itself; its outcome
    # is known here only as a capability boundary and is never counted PASS.
    return result

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()

def callback_oracle():
    import gc
    log=[];state={}
    class Item:
        def call(self,name,value):
            log.append(name)
            if 'raise'in state:raise state['raise']
            gc.collect()
            return value
        def __str__(self):return self.call('str','é')
        def __repr__(self):return self.call('repr',"'é'")
        def __int__(self):return self.call('int',7)
        def __index__(self):return self.call('index',65)
        def __float__(self):return self.call('float',1.25)
    class Mapping:
        def __getitem__(self,key):
            log.append('get:'+key)
            value=state['result']
            if state.get('delete_result'):del state['result']
            gc.collect()
            return value
    item=Item();mapping=Mapping();state['result']=item;rows=[]
    for fmt,args in [('%s %r %a',(item,)*3),('%d %x %f %c',(item,)*4),('%s %*s',(item,item,'x')),('%s %',item),('%(x)..s',mapping),('%(x)s %(y)s',mapping),('%(x)*s',mapping)]:
        log.clear()
        try:outcome={'ok':fmt%args}
        except BaseException as e:outcome={'error':type(e).__name__,'message':str(e)}
        rows.append(dict(outcome=outcome,log=list(log)))
    for fmt,kind in [('%d',TypeError),('%d',ValueError),('%f',TypeError),('%c',TypeError)]:
        log.clear();original=kind('original');state['raise']=original
        try:fmt%item
        except BaseException as e:rows.append(dict(outcome={'error':type(e).__name__,'message':str(e)},same=e is original,log=list(log)))
    del state['raise'];log.clear();state['delete_result']=True
    text='%(x)s'%mapping
    rows.append(dict(outcome={'ok':text},removed='result'not in state,log=list(log)))
    return rows

def main():
    p=argparse.ArgumentParser();p.add_argument('--generate',action='store_true');p.add_argument('--native-exe',type=Path);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/unicode-percent-interim.json');args=p.parse_args()
    assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    data=cases()if args.generate else json.loads((FIXTURES/'unicode_percent_cases.json').read_text())
    expected=[observe(case)for case in data]
    if args.generate:
        for name,rows in [('cases',data),('expected',expected)]:(FIXTURES/f'unicode_percent_{name}.json').write_text(json.dumps(rows,ensure_ascii=True,separators=(',',':'))+'\n',encoding='utf8')
    if args.native_exe is None:return
    native=json.loads(subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True,timeout=60).stdout)
    actual=native['observed'];assert len(actual)==len(data)
    boundary=[i for i,row in enumerate(actual)if'unsupported'in row]
    differences=[i for i,(a,e)in enumerate(zip(actual,expected))if a!=e and i not in boundary]
    unexpected=[i for i in boundary if not data[i].get('boundary')]
    callbacks=callback_oracle()
    callback_differences=[i for i,(actual,expected)in enumerate(zip(native['callbacks'],callbacks))if actual!=expected]
    assert len(callbacks)==len(native['callbacks'])
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),Path(__file__).with_name('unicode_percent.rs'),ROOT/'web-compat-runtime/examples/unicode_percent_corpus.rs',FIXTURES/'unicode_percent_cases.json',FIXTURES/'unicode_percent_expected.json',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(data)-len(differences)-len(boundary),Failed=len(differences)+len(unexpected)+len(callback_differences),ExplicitUnsupported=len(boundary),Differences=differences,UnexpectedUnsupported=unexpected,CallbackPassed=len(callbacks)-len(callback_differences),CallbackFailed=len(callback_differences),CPythonCallbacks=callbacks,NativeCallbacks=native['callbacks'],Cases=data,CPython=expected,Native=actual,SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},PrimarySources=['https://github.com/python/cpython/blob/v3.14.8/Objects/unicodeobject.c','https://docs.python.org/3.14/library/stdtypes.html#printf-style-string-formatting'],NativeFrameworkExecutionDemonstrated=False,Pending=['bytes/bytearray percent formatting','surrogate string storage','width/precision over native allocation capacity','full original FastAPI/Django native execution'])
    args.output.write_text(json.dumps(result,ensure_ascii=True,indent=2)+'\n',encoding='utf8');print(f"Unicode percent: {result['Passed']} passed, {result['Failed']} failed, {len(boundary)} explicit unsupported")
    for i in differences[:25]:print(json.dumps(dict(index=i,case=data[i],expected=expected[i],actual=actual[i]),ensure_ascii=True))
    print(f"Percent callbacks: {result['CallbackPassed']} passed, {result['CallbackFailed']} failed")
    for i in callback_differences:print(json.dumps(dict(index=i,expected=callbacks[i],actual=native['callbacks'][i]),ensure_ascii=True))
    raise SystemExit(bool(differences or unexpected or callback_differences))
if __name__=='__main__':main()
