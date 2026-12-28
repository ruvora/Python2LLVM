"""CPython 3.14 builtin aiter/anext and real anext_awaitable differential."""
import argparse,hashlib,json,os,subprocess,sys
from pathlib import Path
from datetime import datetime,timezone
sys.stdout.reconfigure(encoding='utf8')
ROOT=Path(__file__).resolve().parents[2]
def observed(call):
    try:return {'ok':call()}
    except BaseException as e:return {'error':type(e).__name__,'message':str(e),'value':getattr(e,'value',None)}
def oracle():
    log=[];state={};stop=StopAsyncIteration('stop');error=ValueError('original')
    class Iterator:
        def call(self,name,value):
            log.append(name)
            if state.get('mode')=='drive_stop':raise stop
            if state.get('mode')=='drive_error':raise error
            return value
        def __next__(self):return self.call('__next__',99)
        def send(self,value):return self.call('send',7)
        def throw(self,*args):return self.call('throw',8)
        def close(self):return self.call('close',9)
    iterator=Iterator()
    class Awaitable:
        def __await__(self):
            log.append('__await__')
            if state.get('mode')=='acquire_stop':raise stop
            return iterator
    wrapped=Awaitable();state['wrapped']=wrapped
    class Source:
        def __aiter__(self):
            log.append('__aiter__')
            return state.get('aiter_result',self)
        def __anext__(self):
            log.append('__anext__')
            if state.get('mode')=='sync_stop':raise stop
            return state['wrapped']
    # The native fixture creates these classes with these actual qualnames.
    for cls in (Iterator,Awaitable,Source):cls.__qualname__=cls.__name__
    source=Source();rows={};rows['raw_identity']=[aiter(source)is source,anext(source)is wrapped]
    w=anext(source,'D');rows['wrapper_identity']=[type(w).__name__,iter(w)is w,w.__await__()is w]
    log.clear();results=[observed(lambda:next(w)),observed(lambda:next(w)),observed(lambda:w.send(None)),observed(lambda:w.throw()),observed(lambda:w.close())];rows['repeated_proxy']=dict(results=results,log=list(log))
    for mode in ('drive_stop','acquire_stop','drive_error'):
        log.clear();state['mode']=mode;results=[observed(lambda:next(w)),observed(lambda:w.send(None)),observed(lambda:w.throw()),observed(lambda:w.close())];rows[mode]=dict(results=results,log=list(log))
    state['mode']='sync_stop';rows['sync_stop']=observed(lambda:anext(source,'D'));del state['mode']
    state['wrapped']=7;raw=observed(lambda:anext(source));bad=anext(source,None);later=observed(lambda:next(bad));rows['invalid_wrapped']=[raw,later];state['wrapped']=wrapped
    del Iterator.send;rows['next_vs_send']=[observed(lambda:w.send(None)),observed(lambda:next(w))]
    def fallback(self,name):log.append('__getattr__');raise stop
    Iterator.__getattr__=fallback;rows['lookup_stop']=observed(lambda:w.send(None))
    rows['bad_protocols']=[observed(lambda:aiter(1)),observed(lambda:anext(1))]
    state['aiter_result']=1;rows['bad_aiter_result']=observed(lambda:aiter(source))
    rows['arity']=[observed(call)for call in(lambda:aiter(),lambda:aiter(None,None),lambda:aiter(x=None),lambda:anext(),lambda:anext(None,None,None),lambda:anext(x=None))]
    rows['method_arity']=[observed(call)for call in(lambda:w.__await__(None),lambda:w.__iter__(None),lambda:w.__next__(None),lambda:w.send(),lambda:w.send(None,None),lambda:w.close(None),lambda:w.__await__(x=None))]
    return rows
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/anext-interim.json');args=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle();native=json.loads(subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True,timeout=60).stdout);differences=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/anext.rs',ROOT/'web-compat-runtime/examples/anext_corpus.rs',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},PrimarySources=['https://github.com/python/cpython/blob/v3.14.8/Objects/iterobject.c','https://github.com/python/cpython/blob/v3.14.8/Python/bltinmodule.c','https://docs.python.org/3.14/library/functions.html#anext'],NativeFrameworkExecutionDemonstrated=False,Pending=['complete native type method-descriptor reflection','legacy throw(type,value,tb) on underlying native generator/coroutine','complete original FastAPI/Django native execution'])
    args.output.write_text(json.dumps(result,ensure_ascii=True,indent=2)+'\n',encoding='utf8');print(f"aiter/anext differential: {result['Passed']} passed, {result['Failed']} failed")
    for k in differences:print(json.dumps(dict(case=k,expected=expected[k],actual=native['observed'].get(k)),ensure_ascii=True))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
