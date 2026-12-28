"""Target-native OSError semantics vs the same target's CPython 3.14."""
import argparse,hashlib,json,os,subprocess,sys
from pathlib import Path
from datetime import datetime,timezone
ROOT=Path(__file__).resolve().parents[2]
def row(e):
    r=dict(type=type(e).__name__,args=repr(e.args),str=str(e),repr=repr(e))
    for n in('errno','strerror','filename','filename2','winerror','characters_written'):
        try:r[n]=repr(getattr(e,n))
        except BaseException as error:r[n]=type(error).__name__+':'+str(error)
    return r
def oracle():
    rows={};cases=[(),('x',),(2,'missing'),(2,'missing','one'),(2,'missing','one',5),(2,'missing','one',5,'two'),(2,'missing','one',None,'two'),(2,'missing',None),(True,'x'),(None,'x'),('2','x'),(11,'x',5),(11,'x',1.5)]
    for i,args in enumerate(cases):
        try:rows[f'constructor{i}']=row(OSError(*args))
        except BaseException as error:rows[f'constructor{i}']=dict(error=type(error).__name__,message=str(error))
    for n in[1,2,3,4,10,11,13,17,20,21,32,103,104,108,110,111,114,115,10035,10036,10037,10053,10054,10058,10060,10061]:rows[f'errno{n}']=type(OSError(n,'message')).__name__
    e=OSError(2,'missing','one');e.args=('changed',);rows['mutate_args']=row(e)
    e.errno=[];e.strerror=17;e.filename={};rows['mutate_fields']=row(e)
    for name in('errno','strerror','filename','filename2','winerror'):
        if os.name!='nt'and name=='winerror':continue
        delattr(e,name);rows['delete_'+name]=row(e)
    return rows
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/os-errors-interim.json');a=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle();native=json.loads(subprocess.run([str(a.native_exe.resolve())],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True).stdout);diff=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    a.output.write_text(json.dumps(dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,Platform=sys.platform,NativeBinarySha256=sha(a.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(diff),Failed=len(diff),Differences=diff,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))},Pending=['full POSIX/nt API','NativeIO','OSError member descriptor reflection','complete original FastAPI/Django execution']),indent=2)+'\n',encoding='utf8')
    print(f'OSError: {len(expected)-len(diff)} passed, {len(diff)} failed')
    for k in diff:print(json.dumps(dict(case=k,expected=expected[k],actual=native['observed'].get(k))))
    raise SystemExit(bool(diff))
if __name__=='__main__':main()
