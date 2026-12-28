"""Compare native generator expression lifecycle and API with CPython 3.14."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
def error_observation(call):
    try:call()
    except Exception as error:return {"class":type(error).__name__,"message":str(error)}
    raise AssertionError("expected error")
def oracle():
    result={};g=(item for item in [None,2]);frame=g.gi_frame
    result['created']=[not g.gi_running and not g.gi_suspended,frame.f_back is None,g.gi_code.co_name=='<genexpr>',iter(g) is g]
    result['initial_send']=error_observation(lambda:g.send(42));result['invalid_throw']=error_observation(lambda:g.throw(42));assert next(g) is None
    result['suspended']=[g.gi_suspended,g.gi_frame is frame,frame.f_back is None,g.send('ignored')==2]
    result['exhaustion']=error_observation(lambda:next(g));result['closed']=[not g.gi_running and not g.gi_suspended,g.gi_frame is None,frame.f_back is None]
    g=(item for item in [1]);result['method_errors']=[error_observation(call) for call in (lambda:g.send(),lambda:g.send(None,None),lambda:g.close(None),lambda:g.throw(),lambda:g.send(x=None),lambda:g.__iter__(None),lambda:g.__next__(None))]
    result['attribute_errors']=[error_observation(lambda name=name:setattr(g,name,42)) for name in ('gi_frame','gi_running','__name__','__qualname__','__class__','absent')]
    g.__name__='renamed';g.__qualname__='q';result['name_mutation']=[g.__name__=='renamed',g.__qualname__=='q',g.gi_code.co_name=='<genexpr>']
    throws=[]
    for started in (False,True):
        for kind in (ValueError,StopIteration):
            g=(item for item in [1]);next(g) if started else None;original=kind('payload')
            try:g.throw(original)
            except Exception as error:
                tb=error.__traceback__;own=False
                while tb:
                    own|=tb.tb_frame.f_code.co_name=='<genexpr>';tb=tb.tb_next
                throws.append({'class':type(error).__name__,'message':str(error),'same':error is original,'cause':error.__cause__ is original,'context':error.__context__ is original,'suppressed':error.__suppress_context__,'own_frame':own,'closed':g.gi_frame is None})
    result['throw_states']=throws
    return result
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--native-exe',type=Path,required=True);parser.add_argument('--output',type=Path,default=ROOT/'target/web-compat/generators-interim.json');args=parser.parse_args()
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf-8',check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native['observed'].get(key)!=value]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/generators.rs',ROOT/'web-compat-runtime/examples/generator_corpus.rs',ROOT/'web-compat-runtime/build.rs',ROOT/'web-compat-runtime/Cargo.toml',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],SourceSha256={str(path.relative_to(ROOT)).replace('\\','/'):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],Scope='Native generator-expression lifecycle, detached frame identity, send/close/one-argument throw, PEP479 and readonly API',NativeFrameworkExecutionDemonstrated=False,Sources=['https://github.com/python/cpython/blob/v3.14.8/Objects/genobject.c','https://docs.python.org/3.14/reference/expressions.html#generator-iterator-methods'],Pending=['generator functions and yield-from','asynchronous generators','legacy throw(type,value,traceback)','automatic finalizer cleanup','complete generator type descriptor reflection','full original FastAPI/Django native execution'])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf-8');print(f"Native generator differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native['observed'].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
