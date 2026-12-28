"""CPython 3.14 finite object-protocol oracle; the Rust driver is native, not an interpreter."""
import argparse
from datetime import datetime, timezone
import gc
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[2]

def oracle():
    class A: pass
    class B(A): pass
    class C(A): pass
    class D(B,C): pass
    mro=[c.__name__ for c in D.__mro__ if c is not object]
    class X: pass
    class Y: pass
    class XY(X,Y): pass
    class YX(Y,X): pass
    try:
        class Conflict(XY,YX): pass
        conflict=False
    except TypeError: conflict=True
    events=[]
    class Data:
        def __init__(self): self.value="data-value"
        def __get__(self,instance,owner): events.append("get");gc.collect();return self.value
        def __set__(self,instance,value): events.append("set");gc.collect();self.value=value
    class NonData:
        def __get__(self,instance,owner): events.append("get");return "nondata-value"
    class Owner:
        data=Data()
        nondata=NonData()
        def method(self,value):return self.offset+value
    instance=Owner();instance.__dict__["data"]="instance-shadow";instance.nondata="instance-shadow";instance.offset=7
    before=instance.data;shadow=instance.nondata;instance.data="assigned";after=instance.data;class_access=Owner.data;method=str(instance.method(5))
    descriptors=dict(before=before,nondata_shadow=shadow,after=after,class_access=class_access,method=method,events=events.copy())
    events=[]
    class Callable:
        def __new__(cls,value):events.append("new");return object.__new__(cls)
        def __init__(self,value):events.append("init");self.value=value
        def __call__(self,increment):events.append("call");return self.value+increment
    instance=Callable(7);instance.__call__=None;result=str(instance(5));class_call=dict(result=result,events=events.copy())
    events=[]
    class Descriptor:
        def __set_name__(self,owner,name):events.append(f"set_name:{owner.__name__}.{name}");gc.collect()
    class Base:
        def __init_subclass__(cls,flag="",**kwargs):events.append(f"init_subclass:{cls.__name__}:{flag}");super().__init_subclass__(**kwargs)
    class Meta(type):
        @classmethod
        def __prepare__(meta,name,bases,**kwargs):events.append("prepare");return {}
        def __new__(meta,name,bases,namespace,**kwargs):events.append("meta_new:before");result=super().__new__(meta,name,bases,namespace,**kwargs);events.append("meta_new:after");return result
        def __init__(cls,name,bases,namespace,**kwargs):events.append("meta_init");super().__init__(name,bases,namespace)
    class Child(Base,metaclass=Meta,flag="yes"):
        events.append("body")
        field=Descriptor()
    class_hooks=dict(events=events.copy(),name=Child.__name__,metaclass=type(Child).__name__)
    original=ValueError("identity fixture")
    class FailingDescriptor:
        def __get__(self,instance,owner):raise original
    class FailingOwner:field=FailingDescriptor()
    try:FailingOwner().field
    except ValueError as caught:exception_identity=dict(same_exception=caught is original,type=type(caught).__name__,message=str(caught))
    class NewOnly:
        def __new__(cls,value):return object.__new__(cls)
    class NonInstance:
        def __new__(cls,value):return 99
    original=ValueError("identity")
    class Descriptor:
        def __set_name__(self,owner,name):raise original
    try:
        class Owner:field=Descriptor()
    except Exception as caught:set_name_exception=dict(same_exception=caught is original,type=type(caught).__name__,message=str(caught),cause_none=caught.__cause__ is None,notes=getattr(caught,"__notes__",[]))
    class MetaCall(type):
        def __call__(cls):cls.called=True;return super().__call__()
    class Owner(metaclass=MetaCall):pass
    instance=Owner();metaclass_call=dict(called=Owner.called,instance=type(instance) is Owner)
    return dict(c3_mro=mro,c3_conflict=conflict,descriptors=descriptors,class_call=class_call,class_hooks=class_hooks,exception_identity=exception_identity,new_only=isinstance(NewOnly(7),NewOnly),noninstance_new=str(NonInstance(7)),set_name_exception=set_name_exception,metaclass_call=metaclass_call)

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--native-exe",type=Path,required=True);parser.add_argument("--output",type=Path,default=ROOT/"target/web-compat/object-protocol.json");args=parser.parse_args()
    assert sys.implementation.name=="cpython" and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],text=True,encoding="utf-8",capture_output=True,check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native["observed"].get(key)!=value]
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),ABI=native["abi_fingerprint"],OracleSha256=sha(Path(__file__)),Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native["observed"],NativeFrameworkExecutionDemonstrated=False,Scope="Finite native runtime protocol corpus; no original Python frontend/framework execution demonstrated",Pending=["full object/type/descriptor Python semantics", "custom __getattribute__/__getattr__ and descriptor deletion", "__classcell__/super/__mro_entries__ and custom namespace mappings", "arbitrary metaclasses and extension classes", "weakref/finalizer/resurrection", "full exception hierarchy/traceback/context", "original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8");print(f"Object protocol differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps(result,ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))

if __name__=="__main__":main()
