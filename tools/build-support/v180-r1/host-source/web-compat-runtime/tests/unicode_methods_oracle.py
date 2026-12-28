"""Live CPython 3.14 differential for native scalar substring methods."""
import argparse
from datetime import datetime, timezone
import hashlib,json,os
from pathlib import Path
import subprocess,sys
sys.stdout.reconfigure(encoding='utf8')
ROOT=Path(__file__).resolve().parents[2]
CASES=ROOT/'web-compat-runtime/tests/fixtures/unicode_methods_cases.json'
GOLDEN=CASES.with_name('unicode_methods_expected.json')
def value(raw):
    if isinstance(raw,dict):
        if 'tuple'in raw:return tuple(map(value,raw['tuple']))
        if 'int'in raw:return int(raw['int'])
    return raw
def oracle():
    rows=[]
    for case in json.loads(CASES.read_text(encoding='utf8')):
        try:rows.append({'ok':getattr(case['text'],case['method'])(*map(value,case['args']),**{k:value(v)for k,v in case['kwargs'].items()})})
        except Exception as error:rows.append({'error':type(error).__name__,'message':str(error)})
    return json.loads(json.dumps(rows,ensure_ascii=False))
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def callbacks():
    rows=[];log=[]
    class Index:
        def __init__(self,label,result):self.label=label;self.result=result
        def __index__(self):log.append(self.label);return self.result
    start=Index('start',0);end=Index('end',4)
    for name,args in [('startswith',(1,start,end)),('find',(1,start,end)),('replace',(1,'x',start)),('split',(1,start)),('find',('🙂',start,end))]:
        log.clear()
        try:outcome={'ok':getattr('한🙂ab',name)(*args)}
        except Exception as error:outcome={'error':type(error).__name__,'message':str(error)}
        rows.append({'outcome':outcome,'log':log[:]})
    return rows
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--native-exe',type=Path);parser.add_argument('--write-golden',action='store_true');parser.add_argument('--output',type=Path,default=ROOT/'target/web-compat/unicode-methods-interim.json');args=parser.parse_args()
    assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle()
    if args.write_golden:GOLDEN.write_text(json.dumps(expected,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    if args.native_exe is None:print(f'CPython substring observations: {len(expected)}');return
    native=json.loads(subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf8',timeout=60,check=True).stdout)
    differences=[i for i,(cp,actual)in enumerate(zip(expected,native['observed']))if cp!=actual]
    assert len(native['observed'])==len(expected)
    callback_expected=callbacks();assert native['callbacks']==callback_expected,(native['callbacks'],callback_expected)
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),CASES,GOLDEN,ROOT/'web-compat-runtime/tests/unicode_methods.rs',ROOT/'web-compat-runtime/examples/unicode_methods_corpus.rs',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},Scope='Native scalar Unicode starts/ends/search/count/replace/split/strip/partition with index and keyword/error bounds',NativeFrameworkExecutionDemonstrated=False,Pending=['lone surrogates','Unicode case/property methods','complete string type descriptor reflection','all original FastAPI/Django execution'])
    result['CallbackPassed']=len(callback_expected);result['CallbackFailed']=0;result['Callbacks']=callback_expected
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(f"Native substring differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        cases=json.loads(CASES.read_text(encoding='utf8'));print(json.dumps([{'case':cases[i],'cp':expected[i],'native':native['observed'][i]}for i in differences],ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
