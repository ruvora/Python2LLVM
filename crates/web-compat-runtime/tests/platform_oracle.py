"""Same real filesystem fixture: native Rust backend vs same-target CPython."""
import argparse,hashlib,json,os,subprocess,sys,tempfile
from pathlib import Path
from datetime import datetime,timezone
ROOT=Path(__file__).resolve().parents[2]
def oracle(path):
    st=os.stat(path/'한글.txt');attrs=['st_atime','st_mtime','st_ctime','st_atime_ns','st_mtime_ns','st_ctime_ns']+(['st_birthtime','st_birthtime_ns','st_file_attributes','st_reparse_tag']if os.name=='nt'else['st_blksize','st_blocks','st_rdev'])
    r=dict(sequence=[repr(v)for v in st],attributes={name:repr(getattr(st,name))for name in attrs},repr=repr(st),listing=sorted(os.listdir(path)),backend=os.name)
    try:os.stat(path/'missing')
    except OSError as e:r['missing']=dict(**{'class':type(e).__name__},errno=repr(e.errno),filename=repr(e.filename),str=str(e))
    errors={}
    for name in('stat','lstat','listdir','chdir'):
        messages=[]
        for path in('nul\0path',b'nul\0path'):
            try:getattr(os,name)(path)
            except ValueError as error:messages.append(str(error))
        errors[name]=messages
    r['nul_errors']=errors
    return r
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/platform-interim.json');a=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    with tempfile.TemporaryDirectory(prefix='pyrustc-platform-')as tmp:
        path=Path(tmp);(path/'한글.txt').write_bytes(b'native-content');expected=oracle(path)
        native=json.loads(subprocess.run([str(a.native_exe.resolve()),str(path)],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True).stdout)
        diff=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    a.output.write_text(json.dumps(dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,Platform=sys.platform,NativeBinarySha256=sha(a.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(diff),Failed=len(diff),Differences=diff,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))},Pending=['fd/dir_fd stat','non-scalar Unicode and surrogate escaping','Windows reparse points other than symlinks','128-bit Windows ReFS file IDs','environment mutation','NativeIO/full POSIX','complete framework native execution']),indent=2)+'\n',encoding='utf8')
    print(f'Native platform: {len(expected)-len(diff)} passed, {len(diff)} failed')
    for k in diff:print(json.dumps(dict(case=k,expected=expected[k],actual=native['observed'].get(k)),ensure_ascii=True))
    raise SystemExit(bool(diff))
if __name__=='__main__':main()
