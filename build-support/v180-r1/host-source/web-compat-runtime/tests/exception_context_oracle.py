"""Raise-event context binding vs propagation, including suspended finally."""
import argparse,json,os,subprocess,sys,hashlib
from pathlib import Path
from datetime import datetime,timezone
ROOT=Path(__file__).resolve().parents[2]
def oracle():
    rows={}
    for replacement in (False,True):
        original=ValueError();caller=KeyError();new=IndexError()
        def body():
            try:raise original
            finally:yield 'cleanup'
        g=body();next(g)
        try:raise caller
        except KeyError:
            try:
                if replacement:g.throw(new)
                else:next(g)
            except (ValueError,IndexError)as error:
                same=error is(new if replacement else original)
                context=error.__context__ is(original if replacement else None)
            rows['replacement'if replacement else'pending']=[same,context,sys.exception()is caller]
        g.close()
    e=ValueError();a=KeyError();b=IndexError()
    try:raise a
    except KeyError:
        try:raise e
        except ValueError:pass
    first=e.__context__ is a
    try:raise b
    except IndexError:
        try:raise e
        except ValueError:pass
    rows['new_raise']=[first,e.__context__ is b]
    try:raise b
    except IndexError:
        try:
            try:raise e
            except ValueError:
                e.__context__=a
                raise
        except ValueError:pass
        rows['bare']=[e.__context__ is a,sys.exception()is b]
    return rows
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/exception-context-interim.json');args=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle();native=json.loads(subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True,timeout=60).stdout);differences=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/exception_context_events.rs',ROOT/'web-compat-runtime/examples/exception_context_corpus.rs',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeEmptyPath=True,NativeBinarySha256=sha(args.native_exe),ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},Scope='Exception context per raise event; suspended finally repropagation, replacement, explicit reuse and bare raise',NativeFrameworkExecutionDemonstrated=False)
    args.output.write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');print(f"Exception contexts: {result['Passed']} passed, {result['Failed']} failed")
    for k in differences:print(k,expected[k],native['observed'].get(k))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
