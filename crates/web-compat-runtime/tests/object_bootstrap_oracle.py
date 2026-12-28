"""Compare native object allocation and cooperative initialization with CPython."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import types
from string.templatelib import Template, Interpolation

ROOT = Path(__file__).resolve().parents[2]


def error_observation(call):
    try:
        call()
    except Exception as error:
        return {"class": type(error).__name__, "message": str(error)}
    raise AssertionError("expected an exception")


def oracle():
    result = {}
    class Plain:
        pass
    plain = Plain()
    result["plain"] = {"actual_class": type(plain) is Plain, "error": error_observation(lambda: Plain(1))}
    classes = []
    for name, has_new, has_init in (("InitOnly", False, True), ("NewOnly", True, False), ("Both", True, True)):
        events = []
        def new(cls, *args, _events=events, **kwargs):
            _events.append("new")
            return object.__new__(cls)
        def init(self, *args, _events=events, **kwargs):
            _events.append("init")
            self.seen = args
            self.keywords = kwargs
        namespace = {}
        if has_new:
            namespace["__new__"] = new
        if has_init:
            namespace["__init__"] = init
        cls = type(name, (), namespace)
        value = cls(7, flag=8)
        result[name] = {"actual_class": type(value) is cls, "events": events[:], "payload": value.seen == (7,) and value.keywords == {"flag": 8} if has_init else True}
        classes.append((cls, value))
    result["explicit_new_errors"] = [error_observation(call) for call in (
        lambda: object.__new__(), lambda: object.__new__(1), lambda: object.__new__(Plain, 1), lambda: object.__new__(classes[1][0], 1),
    )]
    result["explicit_init"] = []
    for receiver in (plain, classes[0][1], classes[1][1], 1, []):
        try:
            value = object.__init__(receiver, 1)
            item = {"none": value is None}
        except Exception as error:
            item = {"class": type(error).__name__, "message": str(error)}
        result["explicit_init"].append(item)
    result["unsafe_allocators"] = [error_observation(lambda cls=cls: object.__new__(cls)) for cls in (list, types.FunctionType, types.ModuleType, Template, Interpolation, property, ValueError, type)]
    featureless = object()
    result["object_no_attributes"] = [error_observation(lambda name=name, value=value: setattr(featureless, name, value)) for name, value in (("field", 1), ("__new__", None), ("__class__", Plain))]
    class BadInit:
        def __init__(self):
            return 1
    result["bad_init_return"] = error_observation(BadInit)
    events = []
    class ForeignReturn:
        def __new__(cls, *args):
            events.append("new")
            return 77
        def __init__(self, *args):
            events.append("init")
    value = ForeignReturn(1)
    result["foreign_return"] = {"value": value == 77, "events": events}
    result["immutable_types"] = [error_observation(lambda cls=cls: setattr(cls, "injected", 1)) for cls in (object, type)]
    hook = object.__init_subclass__
    result["init_subclass"] = {"none": hook() is None, "positional": error_observation(lambda: hook(1)), "keyword": error_observation(lambda: hook(flag=1))}
    value = ValueError("payload")
    result["exception_layout"] = {"class": type(value) is ValueError, "text": str(value)}
    value = StopIteration("original")
    BaseException.__init__(value, "base init")
    first = value.value == "original"
    StopIteration.__init__(value, "stop init")
    result["stop_init_independent"] = [first, value.value == "stop init"]
    events = []
    class Meta(type):
        def __new__(cls, *args, **kwargs):
            events.append("meta_new")
            return type.__new__(cls, *args, **kwargs)
        def __init__(self, *args, **kwargs):
            events.append("meta_init")
            type.__init__(self, *args, **kwargs)
    made = Meta("Made", (object,), {})
    result["metaclass_direct"] = {"actual_type": type(made) is Meta, "events": events}
    return result


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/object-bootstrap-interim.json")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    expected = oracle()
    process = subprocess.run([str(args.native_exe.resolve())], env=dict(os.environ, PATH=""), capture_output=True, text=True, encoding="utf-8", check=True, timeout=60)
    native = json.loads(process.stdout)
    differences = [key for key, value in expected.items() if native["observed"].get(key) != value]
    sources = sorted((ROOT / "web-compat-runtime/src").rglob("*.rs")) + [Path(__file__), ROOT / "web-compat-runtime/tests/object_bootstrap.rs", ROOT / "web-compat-runtime/examples/object_bootstrap_corpus.rs", ROOT / "web-compat-runtime/build.rs", ROOT / "web-compat-runtime/Cargo.toml", ROOT / "Cargo.lock"]
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version, NativeBinary=str(args.native_exe.resolve()), NativeBinarySha256=sha(args.native_exe), NativeEmptyPath=True, ABI=native["abi_fingerprint"], SourceSha256={str(path.relative_to(ROOT)).replace("\\", "/"): sha(path) for path in sources}, Passed=len(expected) - len(differences), Failed=len(differences), Differences=differences, CPython=expected, Native=native["observed"], Scope="Native ordinary object allocation, cooperative init, native-layout allocator safety, exception args/value and metaclass allocation", NativeFrameworkExecutionDemonstrated=False, Sources=["https://github.com/python/cpython/blob/v3.14.8/Objects/typeobject.c", "https://github.com/python/cpython/blob/v3.14.8/Objects/exceptions.c"], Pending=["complete builtin wrapper descriptor reflection", "all specialized builtin/exception constructors", "full original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Native object bootstrap differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        print(json.dumps({key: dict(expected=expected[key], native=native["observed"].get(key)) for key in differences}, ensure_ascii=False, indent=2))
    raise SystemExit(bool(differences))


if __name__ == "__main__":
    main()
