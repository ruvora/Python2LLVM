"""Compare actual native super objects with CPython 3.14 cooperative lookup."""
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
    except Exception as error:return dict(**{"class":type(error).__name__},message=str(error))
    raise AssertionError("expected an exception")

def oracle():
    result={}
    class RootClass:
        mark="root"
        def method(self):return self
        cm=classmethod(method)
        sm=staticmethod(lambda value:value)
    RootClass.__name__="Root"
    class Left(RootClass):mark="left"
    class Right(RootClass):mark="right"
    class Leaf(Left,Right):
        def make(self):return super()
    leaf=Leaf();leaf.mark="instance";first=super(Leaf,leaf);following=super(Left,leaf)
    result["diamond"]=[repr(first.mark),repr(following.mark)]
    Right.mark="mutated";result["diamond"].append(repr(following.mark))
    class_bound=super(Leaf,Leaf)
    result["binding"]=dict(instance=first.method() is leaf,class_unbound=class_bound.method is RootClass.method,classmethod=first.cm() is Leaf,staticmethod=first.sm(42)==42)
    result["members"]=dict(thisclass=first.__thisclass__ is Leaf,self=first.__self__ is leaf,selfclass=first.__self_class__ is Leaf,**{"class":first.__class__ is super})
    unbound=super(Leaf)
    result["repr"]=[repr(first),repr(class_bound),repr(unbound)]
    result["none_unbound"]=super(Leaf,None).__self__ is None
    Leaf.parent=unbound;bound=leaf.parent
    result["unbound_descriptor"]=dict(class_same=Leaf.parent is unbound,instance_new=bound is not unbound,self=bound.__self__ is leaf,bound_keeps_identity=bound.__get__(42) is bound)
    events=[];failure=None
    class Descriptor:
        def __get__(self,instance,owner):
            events.append((instance,owner))
            if failure is not None:raise failure
            return 7
    RootClass.field=Descriptor()
    assert first.field==class_bound.field==7
    class Proxy:__class__=Leaf
    proxy=Proxy();assert super(Leaf,proxy).field==7
    class MetaBase(type):field=RootClass.__dict__["field"]
    class Meta(MetaBase):pass
    class C(metaclass=Meta):pass
    assert super(Meta,C).field==7
    result["descriptor_modes"]=[["none" if receiver is None else "instance" if receiver is leaf else "proxy" if receiver is proxy else "type",owner.__name__] for receiver,owner in events]
    failure=IndexError("identity")
    try:first.field;same=False
    except IndexError as error:same=error is failure
    result["descriptor_exception_identity"]=same
    result["missing"]=error_observation(lambda:getattr(first,"absent"))
    result["readonly"]=[error_observation(lambda name=name:setattr(unbound,name,None)) for name in ("__thisclass__","__self__","__self_class__")]
    result["constructor_errors"]=[error_observation(call) for call in (
        lambda:super(1,leaf),lambda:super(Leaf,RootClass()),lambda:super(Leaf,RootClass),lambda:super(Leaf,leaf,None),lambda:super(type=Leaf),
    )]
    getter=unbound.__get__
    result["descriptor_arity"]=[error_observation(lambda:getter()),error_observation(lambda:getter(None,None,None))]
    initializer=unbound.__init__;initializer(Leaf,leaf)
    result["reinit"]=dict(bound=unbound.__self__ is leaf,error=error_observation(lambda:initializer(1,leaf)),atomic=unbound.__self__ is leaf)
    def noargs():return super()
    def deleted(self):del self;return super()
    def missing(self):return super()
    class Empty:
        def make(self):return super()
    del Empty.make.__closure__[0].cell_contents
    class Wrong:
        def make(self):return super()
    Wrong.make.__closure__[0].cell_contents=42
    result["zero_errors"]=[error_observation(call) for call in (noargs,lambda:deleted(leaf),lambda:missing(leaf),lambda:Empty().make(),lambda:Wrong().make())]
    before=leaf.make();Leaf.make.__closure__[0].cell_contents=Left;after=leaf.make()
    result["class_cell_live"]=dict(before=before.__thisclass__ is Leaf,after=after.__thisclass__ is Left,same_receiver=after.__self__ is leaf)
    return result

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--native-exe",type=Path,required=True);parser.add_argument("--output",type=Path,default=ROOT/"target/web-compat/super.json");args=parser.parse_args()
    assert sys.implementation.name=="cpython" and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],env=dict(os.environ,PATH=""),capture_output=True,text=True,encoding="utf-8",check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native["observed"].get(key)!=value]
    sources=sorted((ROOT/"web-compat-runtime/src").rglob("*.rs"))+[Path(__file__),ROOT/"web-compat-runtime/tests/super_native.rs",ROOT/"web-compat-runtime/examples/super_corpus.rs",ROOT/"web-compat-runtime/build.rs",ROOT/"web-compat-runtime/Cargo.toml",ROOT/"Cargo.lock"]
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),NativeEmptyPath=True,ABI=native["abi_fingerprint"],SourceSha256={str(path.relative_to(ROOT)).replace("\\","/"):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native["observed"],Scope="Actual native super identity, live MRO/descriptor/classmethod/static binding, proxy/metaclass lookup and source-frame/free-cell validation",NativeFrameworkExecutionDemonstrated=False,Sources=["https://github.com/python/cpython/blob/v3.14.8/Objects/typeobject.c"],Pending=["native super layout subclasses", "super __class__/layout mutation", "canonical object.__init__/__new__ and complete generic object reflection", "full original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")
    print(f"Native super differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native["observed"].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=="__main__":main()
