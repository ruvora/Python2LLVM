"""Actual suspending async-with phases vs CPython 3.14 source execution."""
import argparse, hashlib, json, os, subprocess, sys
from pathlib import Path
from datetime import datetime, timezone
ROOT=Path(__file__).resolve().parents[2]

def oracle():
    import sys
    def fixture(flow='jump',mode='normal',suppress=False,monkeypatch=False,noneexit=False):
        log=[];entered=['entered'];body_error=ValueError('body_error');exit_error=KeyError('exit_error');active={};frames=[]
        class Pause:
            def __init__(self,tag):self.tag=tag
            def __await__(self):yield self.tag+'-yield'
        class Truth:
            def __bool__(self):
                log.append('truth');active['truth']=sys.exception()
                if mode=='trutherror':raise exit_error
                return suppress
        result=Truth()
        async def child(tag):
            log.append(tag+'.start');active[tag+'_start']=sys.exception()
            try:await Pause(tag)
            finally:log.append(tag+'.resume');active[tag+'_resume']=sys.exception()
            if tag=='exit'and mode=='exiterror':raise exit_error
            return entered if tag=='enter'else result
        class Manager:
            def __aenter__(self):
                log.append('enter.call')
                return 7 if mode=='enterbad'else child('enter')
            def __aexit__(self,*args):
                log.append('exit.call');active['args']=args
                return 7 if mode=='exitbad'else child('exit')
        if noneexit:Manager.__aexit__=None
        def replacement(*args):raise AssertionError('saved bound exit was replaced')
        async def body():
            frames.append(sys._getframe())
            async with Manager() as actual_entered:
                active['entered']=actual_entered
                log.append('body')
                if monkeypatch:Manager.__aexit__=replacement
                frames.append(sys._getframe())
                if flow=='return':return entered
                if flow=='error':raise body_error
            return 'normal'
        return body(),log,entered,body_error,exit_error,active,frames
    def error_json(error,original):
        return dict(**{'class':type(error).__name__},message=str(error),context=type(error.__context__).__name__ if error.__context__ else None,cause=type(error.__cause__).__name__ if error.__cause__ else None,suppressed=error.__suppress_context__,same=error is original)
    rows={}
    for key,flow,suppress in [('normal','jump',False),('return','return',False),('suppressed','error',True)]:
        c,log,entered,e,_,active,frames=fixture(flow=flow,suppress=suppress,monkeypatch=True)
        assert c.send(None)=='enter-yield';assert c.send(None)=='exit-yield'
        try:c.send(None)
        except StopIteration as stop:returned=stop.value is entered if flow=='return'else stop.value=='normal'
        rows[key]=dict(returned=returned,same_frame=frames[0]is frames[1],entered_alias=active['entered']is entered,log=log,active_restored=sys.exception()is None,truth_active=active.get('truth')is e if suppress else False)
    for key,flow,mode,noneexit in [('enter_bad','jump','enterbad',False),('exit_bad','error','exitbad',False),('exit_error','error','exiterror',False),('truth_error','error','trutherror',False),('unsuppressed','error','normal',False),('none_exit','jump','normal',True)]:
        c,log,_,e,child,_,_=fixture(flow,mode,noneexit=noneexit)
        try:
            while True:c.send(None)
        except BaseException as error:description=error_json(error,child if mode in('exiterror','trutherror')else e)
        rows[key]=dict(error=description,log=log,active_restored=sys.exception()is None)
    c,log,*_=fixture();assert c.send(None)=='enter-yield';closed=c.close()is None
    rows['enter_cancel']=dict(closed=closed,log=log,active_restored=sys.exception()is None)
    return rows

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('--native-exe',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/async-context-suspension-interim.json');args=p.parse_args()
    assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    expected=oracle();native=json.loads(subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding='utf8',env=dict(os.environ,PATH=''),check=True,timeout=60).stdout)
    differences=[k for k,v in expected.items()if native['observed'].get(k)!=v]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/async_context_suspension.rs',ROOT/'web-compat-runtime/examples/async_context_suspension_corpus.rs',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeEmptyPath=True,NativeBinarySha256=sha(args.native_exe),ABI=native['abi_fingerprint'],Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],SourceSha256={str(p.relative_to(ROOT)).replace('\\','/'):sha(p)for p in sources},PrimarySources=['https://github.com/python/cpython/blob/v3.14.8/Python/bytecodes.c','https://docs.python.org/3.14/reference/compound_stmts.html#the-async-with-statement'],Scope='Actual source-frame async-with enter/exit suspension, saved exit, exception scopes, return/suppression/cancellation and stage errors; static native callbacks, no Python runtime',NativeFrameworkExecutionDemonstrated=False)
    args.output.write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');print(f"Suspending async with: {result['Passed']} passed, {result['Failed']} failed")
    for k in differences:print(json.dumps(dict(case=k,expected=expected[k],actual=native['observed'].get(k))))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
