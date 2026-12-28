"""CPython 3.14 exception payload mutation oracle for the native runtime subset."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[2]
def oracle():
    result={};error=ValueError("old");old=error.args
    result["initial"]={"args":list(error.args),"stable":old is error.args,"cause_none":error.__cause__ is None,"context_none":error.__context__ is None,"suppress":error.__suppress_context__}
    replacement=("new","pair");error.args=replacement;result["tuple_alias"]={"args":list(error.args),"same":error.args is replacement,"old":list(old)}
    error.args="AZ";result["iterable_chars"]=list(error.args);original=error.args
    try:error.args=42;bad=False
    except TypeError:bad=True
    result["noniterable_atomic"]={"error":bad,"same":original is error.args}
    failure=ValueError("iteration failed")
    class Failing:
        def __init__(self):self.count=0
        def __iter__(self):return self
        def __next__(self):
            self.count+=1
            if self.count==1:return ["temporary"]
            raise failure
    try:error.args=Failing();same=False
    except ValueError as caught:same=caught is failure
    result["iterator_atomic"]={"same_error":same,"same_args":original is error.args,"args":list(error.args)}
    stop=StopIteration("initial");stop.args=("new",);initial=stop.value=="initial";stop.value="changed";stop.args=("later",);result["stop_independent"]={"initial_preserved":initial,"args":list(stop.args),"value":stop.value}
    context=IndexError();error.__context__=context;result["context_only"]={"same_context":error.__context__ is context,"suppress":error.__suppress_context__}
    error.__cause__=None;result["cause_none_suppresses"]={"cause_none":error.__cause__ is None,"same_context":error.__context__ is context,"suppress":error.__suppress_context__}
    strict=[]
    for value in (0,1,None,"yes",True,False):
        try:error.__suppress_context__=value;strict.append(str(error.__suppress_context__))
        except TypeError:strict.append("TypeError")
    result["strict_suppression"]=strict
    try:error.__cause__=1;bad_cause=False
    except TypeError:bad_cause=True
    try:error.__context__=1;bad_context=False
    except TypeError:bad_context=True
    result["invalid_links"]={"cause_error":bad_cause,"context_error":bad_context,"context_kept":error.__context__ is context,"suppress":error.__suppress_context__}
    error.__cause__=error;error.__context__=error;result["self_links"]={"cause":error.__cause__ is error,"context":error.__context__ is error,"suppress":error.__suppress_context__}
    names=("args","__cause__","__context__","__suppress_context__")
    owner=type("Override",(Exception,),dict.fromkeys(names,"class"));custom=owner("original");before=[getattr(custom,name) for name in names]
    for name in names:setattr(custom,name,42)
    result["class_overrides"]={"before":before,"after":[str(getattr(custom,name)) for name in names],"underlying_unchanged":BaseException.args.__get__(custom,owner)==("original",)}
    class Descriptor:
        def __init__(self):self.payload="data"
        def __get__(self,instance,owner):return self.payload
        def __set__(self,instance,value):self.payload=value
    owner.args=Descriptor();before=custom.args=="data";custom.args="assigned";result["data_descriptor"]={"before":before,"after":custom.args=="assigned","underlying_unchanged":BaseException.args.__get__(custom,owner)==("original",)}
    result["stop_text_uses_args"]=str(stop)
    return result
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--native-exe",type=Path,required=True);parser.add_argument("--output",type=Path,default=ROOT/"target/web-compat/exception-payload.json");args=parser.parse_args()
    assert sys.implementation.name=="cpython" and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding="utf-8",check=True,timeout=60);native=json.loads(process.stdout);differences=[key for key,value in expected.items() if native["observed"].get(key)!=value]
    sources=[Path(__file__),ROOT/"web-compat-runtime/tests/exception_payload.rs",ROOT/"web-compat-runtime/src/protocol.rs",ROOT/"web-compat-runtime/src/heap.rs"]
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),ABI=native["abi_fingerprint"],SourceSha256={str(path.relative_to(ROOT)).replace("\\","/"):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native["observed"],NativeFrameworkExecutionDemonstrated=False,Scope="Native exception payload getter/setter, tuple alias, transactional iterable assignment and override rules",Sources=["https://raw.githubusercontent.com/python/cpython/v3.14.8/Objects/exceptions.c"],Pending=["Python traceback objects", "exception __class__ mutation/layout changes", "arbitrary custom attribute overrides", "full original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8");print(f"Exception payload differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native["observed"].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=="__main__":main()
