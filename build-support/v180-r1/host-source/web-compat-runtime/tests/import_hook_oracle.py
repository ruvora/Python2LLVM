"""Actual CPython imports versus native registered-initializer/import-hook APIs.

The native corpus exercises runtime APIs; source AOT lowering is tested by the
separate compiler fixtures. Custom hook results are intentionally arbitrary.
"""
import argparse
import builtins
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import FunctionType, SimpleNamespace
import warnings

ROOT=Path(__file__).resolve().parents[2]
PKG="native_hook_fixture_pkg"

@contextmanager
def fixture():
    with tempfile.TemporaryDirectory(prefix="pyrustc-import-oracle-") as directory:
        root=Path(directory);package=root/PKG;package.mkdir();(package/"sub").mkdir()
        for path,text in {package/"__init__.py":"value=42\nexisting=7\n__all__=['child','missing']\n",package/"child.py":"value=42\n",package/"broken.py":"import missing_native_dependency\n",package/"sub/__init__.py":"value=42\n",package/"sub/leaf.py":"value=42\n",root/"native_hook_fixture_plain.py":"value=42\n"}.items():path.write_text(text,encoding="utf-8")
        sys.path.insert(0,directory)
        try:yield
        finally:
            sys.path.remove(directory)
            for name in list(sys.modules):
                if name==PKG or name.startswith(PKG+".") or name=="native_hook_fixture_plain":del sys.modules[name]

def default_case(mode):
    with fixture():
        name=PKG;fromlist=None;level=0;namespace={"__name__":PKG+".caller","__package__":PKG}
        if mode=="absolute_dotted":name=PKG+".child"
        elif mode=="absolute_from":name=PKG+".child";fromlist=("value",)
        elif mode=="from_child":fromlist=("child",)
        elif mode=="missing_child":fromlist=("missing",)
        elif mode=="broken_child":fromlist=("broken",)
        elif mode=="star":fromlist=("*",)
        elif mode=="relative":name="child";level=1
        elif mode=="relative_empty":name="";fromlist=("child",);level=1
        elif mode=="relative_up":name="child";namespace["__package__"]=PKG+".sub";level=2
        elif mode=="fallback_name":name="child";del namespace["__package__"];level=1
        elif mode=="fallback_path":name="child";del namespace["__package__"];namespace["__name__"]=PKG;namespace["__path__"]=None;level=1
        elif mode=="spec_parent":name="child";del namespace["__package__"];namespace["__spec__"]=SimpleNamespace(parent=PKG);level=1
        elif mode=="invalid_from_package":fromlist=(1,)
        elif mode=="invalid_from_plain":name="native_hook_fixture_plain";fromlist=(1,)
        elif mode=="empty_absolute":name=""
        elif mode=="negative_level":level=-1
        elif mode=="relative_no_parent":namespace["__package__"]="";level=1
        elif mode=="relative_beyond":level=2
        elif mode=="relative_no_globals":namespace=None;level=1
        elif mode=="relative_omitted_globals":name="child";level=1
        elif mode=="relative_missing_name":namespace={};level=1
        elif mode=="keyword_import":name="child";level=1;fromlist=("value",)
        elif mode=="none_cache_child":sys.modules[PKG+".child"]=None;fromlist=("child",)
        elif mode=="primitive_cache":name=PKG+".child";sys.modules[name]=17;fromlist=("value",)
        else:raise AssertionError(mode)
        try:
            if mode=="relative_omitted_globals":module=builtins.__import__(name,level=level)
            elif mode=="keyword_import":module=builtins.__import__(name=name,globals=namespace,locals=None,fromlist=fromlist,level=level)
            else:module=builtins.__import__(name,namespace,None,fromlist,level)
            result={"value":str(module)} if isinstance(module,int) else {"module":module.__name__}
        except ModuleNotFoundError as error:result={"error":type(error).__name__,"dependency":error.name=="missing_native_dependency"}
        except Exception as error:result={"error":type(error).__name__}
        if mode in ("star","from_child","missing_child"):return {"result":result,"child_loaded":PKG+".child" in sys.modules,"missing_loaded":PKG+".missing" in sys.modules}
        return result

def hook_case():
    events=[];namespace={"__name__":"caller","__import__":None}
    code=next(value for value in compile("def request():\n from ..original.child import member\n","hook_fixture.py","exec").co_consts if hasattr(value,"co_code"))
    fromlist=next(value for value in code.co_consts if isinstance(value,tuple))
    def hook(label):
        def call(name,globals,locals,from_list,level):
            events.append([label,name,globals is namespace,locals is None,from_list is fromlist,str(level)])
            return SimpleNamespace(member=17)
        return call
    first={"__import__":hook("old")};namespace["__builtins__"]=first;old=FunctionType(code,namespace)
    namespace["__builtins__"]={"__import__":hook("new")};new=FunctionType(code,namespace)
    old();new();first["__import__"]=hook("mutated");old()
    return events

def scope_case():
    events=[];namespace={"__name__":"scope_fixture"};class_locals={}
    def hook(name,globals,locals,fromlist,level):
        expected=namespace if scope=="module" else class_locals if scope=="class" else None
        events.append([scope,name,globals is namespace,locals is expected,fromlist is None,str(level)])
        return 17
    class Meta(type):
        @classmethod
        def __prepare__(meta,name,bases):return class_locals
    namespace.update(__builtins__={"__import__":hook,"__build_class__":builtins.__build_class__},Meta=Meta)
    scope="module";exec("import plain",namespace)
    scope="class";exec("class C(metaclass=Meta):\n import plain\n",namespace)
    scope="function";exec("def function():\n import plain\nfunction()\n",namespace)
    return events

def oracle():
    modes=("absolute_dotted","absolute_from","from_child","missing_child","broken_child","star","relative","relative_empty","relative_up","fallback_name","fallback_path","spec_parent","invalid_from_package","invalid_from_plain","empty_absolute","negative_level","relative_no_parent","relative_beyond","relative_no_globals","relative_omitted_globals","relative_missing_name","keyword_import","none_cache_child","primitive_cache")
    with warnings.catch_warnings():
        warnings.simplefilter("ignore",ImportWarning)
        result={mode:default_case(mode) for mode in modes}
    result["hook_snapshot_identity"]=hook_case()
    result["scope_locals_identity"]=scope_case()
    return result

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--native-exe",type=Path,required=True);parser.add_argument("--output",type=Path,default=ROOT/"target/web-compat/import-hooks.json");args=parser.parse_args()
    assert sys.implementation.name=="cpython" and sys.version_info[:2]==(3,14)
    expected=oracle();process=subprocess.run([str(args.native_exe.resolve())],capture_output=True,text=True,encoding="utf-8",check=True,timeout=60);native=json.loads(process.stdout)
    differences=[key for key,value in expected.items() if native["observed"].get(key)!=value]
    sources=[Path(__file__),ROOT/"web-compat-runtime/tests/import_hooks.rs",ROOT/"web-compat-runtime/src/import_hooks.rs",ROOT/"web-compat-runtime/src/builtins.rs"]
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,NativeBinary=str(args.native_exe.resolve()),NativeBinarySha256=sha(args.native_exe),ABI=native["abi_fingerprint"],SourceSha256={str(path.relative_to(ROOT)).replace("\\","/"):sha(path) for path in sources},Passed=len(expected)-len(differences),Failed=len(differences),Differences=differences,CPython=expected,Native=native["observed"],NativeFrameworkExecutionDemonstrated=False,Scope="Native registered module engine/default import hook and captured-builtin statement dispatch; source lowering verified separately",Sources=["https://raw.githubusercontent.com/python/cpython/v3.14.8/Python/ceval.c", "https://raw.githubusercontent.com/python/cpython/v3.14.8/Python/import.c", "https://raw.githubusercontent.com/python/cpython/v3.14.8/Lib/importlib/_bootstrap.py"],Pending=["arbitrary custom builtin mappings", "warnings for __package__/__spec__ disagreement or name/path fallback", "runtime extension/meta-path finders", "complete original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8");print(f"Import hook differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:print(json.dumps({key:dict(expected=expected[key],native=native["observed"].get(key)) for key in differences},ensure_ascii=False,indent=2))
    raise SystemExit(bool(differences))
if __name__=="__main__":main()
