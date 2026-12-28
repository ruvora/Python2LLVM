"""Compare supported native Set/FrozenSet semantics with actual CPython 3.14."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import types
ROOT=Path(__file__).resolve().parents[2]
def error_observation(call):
    try:call()
    except Exception as error:return {'class':type(error).__name__,'message':str(error)}
    raise AssertionError('expected error')
def numbers(value):return sorted(map(str,value))
def oracle():
    result={};s={True,1,1.0};result['numeric_dedup']=[len(s)==1,type(next(iter(s))) is bool,1 in s]
    s={1,2};f=frozenset({1});other=[2,3,3]
    result['operations']=[{'kind':type(value).__name__,'items':numbers(value)} for owner in (s,f) for method in ('union','intersection','difference','symmetric_difference') for value in (getattr(owner,method)(other),)]
    result['comparisons']=[f==s,f!=s,f<s,f<=s,f>s,f>=s]
    empty1=frozenset();empty2=frozenset();result['copy_identity']=[frozenset(f)is f,f.copy()is f,s.copy()is not s,empty1 is not empty2]
    iterator=iter(s);s.add(4);sticky=[error_observation(lambda:next(iterator)) for _ in range(2)];s.discard(4);sticky.append(error_observation(lambda:next(iterator)));result['iterator_sticky']=sticky
    iterator=iter(s);next(iterator);s.discard(2);s.add(3);result['same_size']=[next(iterator)==3,next(iterator,None)is None]
    logs=[]
    for method in ('difference_update','intersection_update','symmetric_difference_update'):
        s={1,2,3};events=[]
        def gen():
            for value in (1,2):events.append(str(len(s)));yield value
        getattr(s,method)(gen());logs.append(events)
    result['callback_logs']=logs;early=[]
    for method in ('intersection','issuperset','isdisjoint'):
        s={1};events=[]
        def gen():
            for value in (1,2,3):events.append(value);yield value
        getattr(s,method)(gen());early.append(len(events))
    result['early_stop']=early;partial=[]
    for method in ('difference_update','intersection_update'):
        s={1,2,3}
        def fail():yield 1;raise ValueError('iterator failed')
        error=error_observation(lambda:getattr(s,method)([1,2],fail()));partial.append({'error':error,'items':numbers(s)})
    result['failure_commit']=partial
    result['constructor_errors']=[error_observation(call) for cls in (set,frozenset) for call in (lambda cls=cls:cls(None,None),lambda cls=cls:cls(iterable=None),lambda cls=cls:cls(1))]
    s=set();result['unhashable']=[error_observation(lambda value=value:s.add(value)) for value in ([],{},s,types.CellType())];result['empty_pop']=error_observation(s.pop)
    result['repr']=[repr(set()),repr({1}),repr(frozenset({1})),repr(frozenset())]
    return result
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--native-exe',type=Path,required=True);parser.add_argument('--output',type=Path,default=ROOT/'target/web-compat/sets-interim.json');args=parser.parse_args()
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=''),capture_output=True,text=True,encoding='utf-8',check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native['observed'].get(key)!=value]
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[Path(__file__),ROOT/'web-compat-runtime/tests/sets.rs',ROOT/'web-compat-runtime/examples/set_corpus.rs',ROOT/'web-compat-runtime/build.rs',ROOT/'web-compat-runtime/Cargo.toml',ROOT/'Cargo.lock']
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native['abi_fingerprint'],SourceSha256={str(path.relative_to(ROOT)).replace('\\','/'):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native['observed'],Scope='Actual native set/frozenset values, primitive/identity key subset, methods, partial commit, iterator mutation and frozen identity',NativeFrameworkExecutionDemonstrated=False,Sources=['https://github.com/python/cpython/blob/v3.14.8/Objects/setobject.c','https://docs.python.org/3.14/library/stdtypes.html#set-types-set-frozenset'],Pending=['tuple/frozenset recursive hashing','NaN boxed identity','custom key hash/equality','mutable set lookup via temporary frozenset hashing','native set layout subclasses','complete type descriptor reflection','full original FastAPI/Django native execution'])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf-8');print(f"Native set differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native['observed'].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=='__main__':main()
