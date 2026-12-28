"""Live CPython oracle for native str.format field lookup and formatting."""
import argparse,json,os,hashlib,sys,subprocess
sys.stdout.reconfigure(encoding='utf8')
from pathlib import Path
from datetime import datetime,timezone
ROOT=Path(__file__).resolve().parents[2];CASES=ROOT/'web-compat-runtime/tests/fixtures/unicode_format_cases.json';GOLDEN=CASES.with_name('unicode_format_expected.json')
def value(raw):
    if isinstance(raw,dict):
        if 'dict'in raw:return {value(k):value(v)for k,v in raw['dict']}
        if 'tuple'in raw:return tuple(map(value,raw['tuple']))
    return raw
def oracle():
    rows=[]
    for case in json.loads(CASES.read_text(encoding='utf8')):
        try:rows.append({'ok':case['fmt'].format(*map(value,case['args']),**{k:value(v)for k,v in case['kwargs'].items()})})
        except Exception as error:rows.append({'error':type(error).__name__,'message':str(error)})
    return rows
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def callbacks():
    log=[]
    class Item:
        @property
        def field(self):log.append('get');return self
        def __str__(self):log.append('str');return 'X'
        def __format__(self,spec):log.append('format:'+spec);return 'O'+spec
    class Width:
        def __format__(self,spec):log.append('width');return '4'
    rows=[];x=Item();width=Width()
    for template in ('{x.field!s:>{width}}','{x.field:>{width}}','{x}{','{missing} {x}','{x.field!z:{width}}'):
        log.clear()
        try:outcome={'ok':template.format(x=x,width=width)}
        except Exception as error:outcome={'error':type(error).__name__,'message':str(error)}
        rows.append({'outcome':outcome,'log':log[:]})
    return rows
def main():
    parser=argparse.ArgumentParser();parser.add_argument('--write-golden',action='store_true');parser.add_argument('--native-exe',type=Path);parser.add_argument('--output',type=Path,default=ROOT/'target/web-compat/unicode-format-interim.json');args=parser.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14);expected=oracle()
    if args.write_golden:GOLDEN.write_text(json.dumps(expected,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    if args.native_exe is None:print(len(expected),'CP format observations');return
    native=json.loads(subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf8',check=True,timeout=60).stdout);assert len(native['observed'])==len(expected);unsupported=[i for i,row in enumerate(native['observed'])if 'unsupported'in row];differences=[i for i,(a,b)in enumerate(zip(expected,native['observed']))if a!=b and i not in unsupported]
    callback_expected=callbacks();assert native['callbacks']==callback_expected,(native['callbacks'],callback_expected)
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),CASES,GOLDEN,ROOT/'web-compat-runtime/tests/unicode_format.rs',ROOT/'Cargo.lock'];report=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences)-len(unsupported),Failed=len(differences),Differences=differences,Unsupported=unsupported,CallbackPassed=len(callback_expected),CallbackFailed=0,Callbacks=callback_expected,SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},NativeFrameworkExecutionDemonstrated=False,Pending=['underlying primitive attribute access','str.format_map','lone-surrogate values','formatting mini-language existing explicit unsupported specifiers','complete original FastAPI/Django execution']);args.output.write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(f"Native str.format: {report['Passed']} passed, {report['Failed']} failed, {len(unsupported)} explicitly unsupported")
    if differences:
        cases=json.loads(CASES.read_text(encoding='utf8'));print(json.dumps([{'case':cases[i],'cp':expected[i],'native':native['observed'][i]}for i in differences],ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
