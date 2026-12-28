"""Actual native async-generator/operation lifecycle vs CPython 3.14."""
import argparse,json,os,subprocess,sys,hashlib
from pathlib import Path
from datetime import datetime,timezone
sys.stdout.reconfigure(encoding='utf8')
ROOT=Path(__file__).resolve().parents[2]

def observed(call):
    try:return {'ok':call()}
    except BaseException as e:return {'error':type(e).__name__,'message':str(e),'value':getattr(e,'value',None)}

async def sequence():
    value=yield 1
    yield value

def close(g):
    observed(lambda:g.aclose().send(None))

def oracle():
    rows={};g=sequence();op=g.__anext__()
    rows['identity']=[type(g).__name__,type(op).__name__]
    rows['created']=[True,not g.ag_running,not g.ag_suspended,g.ag_frame.f_back is None,iter(op)is op,op.__await__()is op]
    first=observed(lambda:op.send(None));reuse=observed(lambda:op.send(None));second=observed(lambda:g.asend(7).send(None));last=observed(lambda:g.__anext__().send(None));rows['sequence']=[first,reuse,second,last,g.ag_frame is None];close(g)
    g=sequence();error=observed(lambda:g.asend(2).send(None));first=observed(lambda:g.__anext__().send(None));op=g.asend(5);value=observed(lambda:op.send(9));rows['initial_and_override_send']=[error,first,value];close(g)
    injected=[]
    for started in (False,True):
        for kind in (ValueError,StopIteration,StopAsyncIteration):
            g=sequence()
            if started:observed(lambda:g.__anext__().send(None))
            op=g.athrow(kind('injected'));injected.append(observed(lambda:op.send(None)));close(g)
    rows['injected']=injected
    g=sequence();op=g.athrow(1);rows['bad_throw_then_reuse']=[observed(lambda:op.send(None)),observed(lambda:op.send(None))];close(g)
    g=sequence();op=g.athrow(ValueError('injected'));rows['throw_initial_send']=[observed(lambda:op.send(1)),observed(lambda:op.send(None))];close(g)
    async def ignores_exit():
        try:yield 1
        except GeneratorExit:yield 2
    g=ignores_exit();observed(lambda:g.__anext__().send(None));op=g.aclose();ignored=observed(lambda:op.send(None));frame=g.ag_frame is not None;again=observed(lambda:g.aclose().send(None));last=observed(lambda:g.__anext__().send(None));rows['ignored_close']=[ignored,frame,again,last];close(g)
    class Delay:
        def __await__(self):
            value=yield 99
            return value
    async def scheduled():
        value=await Delay()
        yield value
    g=scheduled();op=g.__anext__();first=observed(lambda:op.send(None));flags=[g.ag_running,g.ag_suspended,g.ag_frame.f_back is None,g.ag_await is not None];other=g.__anext__();running=observed(lambda:other.send(None));resumed=observed(lambda:op.send(8));rows['pending_await']=[first,flags,running,resumed,not g.ag_running];close(g)
    g=sequence();op=g.__anext__();closed=op.close();rows['close_created_operation']=[closed,g.ag_frame is None,observed(lambda:op.send(None))];close(g)
    return rows

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/async-generator-interim.json');args=p.parse_args()
    assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle();native=json.loads(subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf8',check=True,timeout=60).stdout)
    differences=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/async_generators.rs',ROOT/'web-compat-runtime/examples/async_generator_corpus.rs',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},PrimarySources=['https://github.com/python/cpython/blob/v3.14.8/Objects/genobject.c','https://peps.python.org/pep-0525/'],NativeFrameworkExecutionDemonstrated=False,Scope='AOT async-generator, ASend/AThrow lifecycle and first actual suspension/resume; compiler protected suspension integration is a separate phase',Pending=['legacy throw(type,value,tb)','asyncgen finalization hooks/unawaited operation warnings','complete asyncgen method descriptors/type reflection','complete original FastAPI/Django native execution'])
    args.output.write_text(json.dumps(result,ensure_ascii=True,indent=2)+'\n',encoding='utf8');print(f"Async-generator differential: {result['Passed']} passed, {result['Failed']} failed")
    for k in differences:print(json.dumps(dict(case=k,expected=expected[k],actual=native['observed'].get(k)),ensure_ascii=True))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
