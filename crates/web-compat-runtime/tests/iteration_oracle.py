"""CPython 3.14 native iterator, exception ancestry and builtins snapshot oracle."""
import argparse
import builtins
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[2]
def value(item):
    return str(item) if isinstance(item,int) and not isinstance(item,bool) else item

def oracle():
    result={}
    source=[None,1];iterator=iter(source);first=next(iterator);source.append(2);result["live_list"]=[value(first),value(next(iterator)),value(next(iterator))]
    result["iterator_identity"]=iter(iterator) is iterator
    result["exhausted_default"]=next(iterator,"done")
    result["unicode"]=[value(x) for x in "A한😀"]
    result["bytes"]=[value(x) for x in bytes([0,128,255])]
    result["tuple"]=[value(x) for x in (True,None)]
    for mode in ("delete_seen","delete_unseen","size_failure"):
        source={"a":None,"b":None};iterator=iter(source);first=next(iterator)
        if mode=="size_failure":
            source["c"]=None
            try:next(iterator);one=False
            except RuntimeError:one=True
            del source["c"]
            try:next(iterator);two=False
            except RuntimeError:two=True
            result[mode]=[one,two]
        else:
            del source["a" if mode=="delete_seen" else "b"];source["c"]=None
            second=next(iterator)
            try:next(iterator);error=False
            except RuntimeError:error=True
            except StopIteration:error=False
            result[mode]={"values":[first,second],"keys_error":error}
    class Sequence:
        def __getitem__(self,index):
            if index==0:return None
            if index==1:return 9
            raise IndexError("done")
    result["sequence_fallback"]=[value(x) for x in Sequence()]
    Sequence.__iter__=None
    try:iter(Sequence());result["iter_none_blocks_sequence"]=False
    except TypeError:result["iter_none_blocks_sequence"]=True
    class Done(StopIteration):pass
    error=Done("payload")
    class UserIterator:
        def __init__(self):self.count=0
        def __iter__(self):return self
        def __next__(self):
            self.count+=1
            if self.count==1:raise error
            return "resumed"
    iterator=UserIterator()
    try:next(iterator);same=False
    except Done as caught:same=caught is error
    result["resumable_stop"]={"same":same,"payload":error.value,"resumed":next(iterator)}
    result["stop_mro"]=[x.__name__ for x in Done.__mro__]
    fake=type("StopIteration",(Exception,),{})
    result["name_lookalike"]=isinstance(fake(),StopIteration)
    namespace={"__builtins__":builtins.__dict__}
    exec("def old():return len([])\n",namespace)
    custom={"len":lambda source:99};namespace["__builtins__"]=custom
    exec("def new():return len([])\n",namespace)
    before=[namespace["old"](),namespace["new"]()]
    custom["len"]=lambda source:77
    after=[namespace["old"](),namespace["new"]()]
    result["function_builtins_capture"]={"before":before,"after":after}
    result["object_type_cycle"]={"type_type":type(type) is type,"object_type":type(object) is type,"bool_int":issubclass(bool,int)}
    return result

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--native-exe",type=Path,required=True);parser.add_argument("--output",type=Path,default=ROOT/"target/web-compat/iteration.json");args=parser.parse_args()
    assert sys.implementation.name=="cpython" and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding="utf-8",check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native["observed"].get(key)!=value]
    sources=[Path(__file__),ROOT/"web-compat-runtime/tests/iterators.rs",ROOT/"web-compat-runtime/src/iterators.rs",ROOT/"web-compat-runtime/src/builtins.rs",ROOT/"web-compat-runtime/src/heap.rs",ROOT/"web-compat-runtime/src/protocol.rs"]
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),ABI=native["abi_fingerprint"],SourceSha256={str(path.relative_to(ROOT)).replace("\\","/"):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native["observed"],NativeFrameworkExecutionDemonstrated=False,Scope="Finite native builtin/sequence/custom iteration, typed exception ancestry, canonical object/type and function builtins snapshot corpus",Pending=["concrete builtin iterator type identities", "callable/sentinel iter form", "async iteration", "full exception traceback/context/args mutation/serialization", "complete builtin constructors/functions and extension classes", "full Python data model", "original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8");print(f"Iterator/builtins differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native["observed"].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=="__main__":main()
