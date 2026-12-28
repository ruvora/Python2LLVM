"""Compare no-await native coroutine and immediate await protocol with CPython."""
import argparse,json,sys,os,subprocess,hashlib
from pathlib import Path
from datetime import datetime,timezone
sys.stdout.reconfigure(encoding='utf8')
ROOT=Path(__file__).resolve().parents[2]
def error_observation(call):
    try:call()
    except BaseException as error:return {'class':type(error).__name__,'message':str(error)}
    raise AssertionError('expected exception')
def factory(value):
    async def body(value):return value
    return body(value)
def drive(value):
    async def driver():return await value
    c=driver()
    try:
        try:c.send(None)
        except StopIteration as error:return error.value
    finally:c.close()
def oracle():
    rows={};c=factory(7);frame=c.cr_frame;rows['created']=[not c.cr_running and not c.cr_suspended,c.__name__=='body',c.__qualname__=='factory.<locals>.body',bool(c.cr_code.co_flags&128),frame.f_back is None,frame.f_code is c.cr_code];rows['initial_send']=error_observation(lambda:c.send(1));a=c.__await__();b=c.__await__();rows['await_wrapper']=[type(a).__name__=='coroutine_wrapper',a is not b,iter(a)is a]
    try:next(a)
    except StopIteration as error:rows['first_result']=[error.value==7,error.args==(7,)]
    rows['frame_closed']=[c.cr_frame is None,not c.cr_running,frame.f_back is None];rows['reuse']=[error_observation(call)for call in (lambda:c.send(None),lambda:c.send(1),lambda:next(a),lambda:next(b))];c.close()
    c=factory(None);rows['method_errors']=[error_observation(call)for call in (lambda:c.send(),lambda:c.send(None,None),lambda:c.close(None),lambda:c.throw(),lambda:c.send(x=None),lambda:c.__await__(None))];rows['attribute_errors']=[error_observation(lambda name=name:setattr(c,name,42))for name in ('cr_frame','cr_running','__name__','__qualname__','__class__','absent')];c.close()
    throws=[]
    for kind in (ValueError,StopIteration):
        child=factory(None);throws.append(error_observation(lambda:child.throw(kind('injected'))));child.close()
    rows['created_throw']=throws;rows['closed_invalid_throw']=error_observation(lambda:c.throw(1));errors=[]
    for kind in (ValueError,StopIteration):
        original=kind('body failure')
        async def body():raise original
        child=body()
        try:child.send(None)
        except BaseException as error:errors.append({'class':type(error).__name__,'same':error is original,'cause':error.__cause__ is original,'context':error.__context__ is original,'suppressed':error.__suppress_context__,'message':str(error)})
        finally:child.close()
    rows['body_errors']=errors;log=[]
    class Iterator:
        def __iter__(self):raise AssertionError('must not call iter')
        def __next__(self):log.append('next');error=StopIteration('args differ from .value');error.value=8;raise error
    class Awaitable:
        def __await__(self):log.append('await');return iterator
    iterator=Iterator();custom=Awaitable();rows['custom_await']=[drive(custom)==8,log==['await','next']];iterator=1;rows['bad_await_result']=error_observation(lambda:drive(custom));rows['bad_await_input']=error_observation(lambda:drive(1))
    class SuspendedIterator:
        def __next__(self):log.append('next');return 99
    iterator=SuspendedIterator();log.clear()
    async def suspended():return await custom
    c=suspended();yielded=c.send(None);rows['suspension_boundary']={'unsupported':yielded==99,'next_calls':log.count('next')};c.close()
    return rows
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/coroutines-interim.json');args=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14);expected=oracle();native=json.loads(subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf8',check=True,timeout=60).stdout);differences=[k for k,v in expected.items()if native['observed'].get(k)!=v];sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/coroutines.rs',ROOT/'web-compat-runtime/examples/coroutine_corpus.rs',ROOT/'Cargo.lock'];result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},NativeFrameworkExecutionDemonstrated=False,Scope='No-await coroutine core and immediate-completion await; suspension row compares only a first-yield boundary, not scheduling success',Pending=['scheduler/CPS suspension','legacy throw(type,value,tb)','automatic unawaited warnings/finalizer','origin tracking','complete coroutine/wrapper type reflection','complete original FastAPI/Django native execution']);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(f"Native coroutine differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({k:dict(expected=expected[k],native=native['observed'].get(k))for k in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
