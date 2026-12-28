"""Actual CPython 3.14 operator/truth oracle for the native runtime subset."""
import argparse
from datetime import datetime, timezone
import gc
import hashlib
import json
import operator
from pathlib import Path
import subprocess
import sys
import warnings

ROOT = Path(__file__).resolve().parents[2]


def method(events, label, value):
    def call(*arguments):
        events.append(label)
        gc.collect()
        return value
    return call


def observe(events, call):
    try:
        value = call()
        if value is NotImplemented:
            value = "NotImplemented"
        elif isinstance(value, int) and not isinstance(value, bool):
            value = str(value)
        result = {"value": value}
    except Exception as error:
        result = {"error": type(error).__name__}
    return {"result": result, "events": events.copy()}


def binary_case(mode, operation):
    events = []
    a = type("A", (), {})
    b = type("B", (a,) if mode.startswith("subclass") else (), {})
    forward, reflected, apply = {"add": ("__add__", "__radd__", operator.add), "sub": ("__sub__", "__rsub__", operator.sub), "mul": ("__mul__", "__rmul__", operator.mul)}[operation]
    declined = mode in ("decline", "same_decline", "both_decline", "none_reflected")
    if mode != "missing_forward":
        setattr(a, forward, method(events, "A.forward", NotImplemented if declined else None if mode == "forward_none_value" else "left"))
    if mode == "forward_none_slot":
        setattr(a, forward, None)
    setattr(a, reflected, method(events, "A.reflected", "inherited"))
    if mode != "subclass_inherited":
        setattr(b, reflected, method(events, "B.reflected", NotImplemented if mode in ("subclass_decline", "both_decline") else "right"))
    if mode == "none_reflected":
        setattr(b, reflected, None)
    return observe(events, lambda: apply(a(), a() if mode == "same_decline" else b()))


def truth_case(mode):
    events = []
    a = type("A", (), {})
    def set_method(name, label, value):
        setattr(a, name, method(events, label, value))
    if mode == "bool_false":
        set_method("__bool__", "bool", False)
        set_method("__len__", "len", 8)
    elif mode == "bool_int": set_method("__bool__", "bool", 1)
    elif mode == "bool_notimplemented": set_method("__bool__", "bool", NotImplemented)
    elif mode == "bool_none_slot": a.__bool__ = None
    elif mode == "len_zero": set_method("__len__", "len", 0)
    elif mode == "len_positive": set_method("__len__", "len", 3)
    elif mode == "len_negative": set_method("__len__", "len", -1)
    elif mode == "len_overflow": set_method("__len__", "len", 1 << 100)
    elif mode == "len_float": set_method("__len__", "len", 1.5)
    elif mode in ("len_index", "index_nonint"):
        index = type("Index", (), {"__index__": method(events, "index", 7 if mode == "len_index" else 7.0)})
        set_method("__len__", "len", index())
    elif mode == "len_bool": set_method("__len__", "len", True)
    elif mode not in ("default", "instance_shadow"): raise AssertionError(mode)
    value = a()
    if mode == "instance_shadow": value.__bool__ = None
    return observe(events, lambda: bool(value))


def oracle():
    result = {}
    for mode in ("forward", "decline", "subclass_override", "subclass_decline", "subclass_inherited", "same_decline", "both_decline", "none_reflected", "forward_none_slot", "forward_none_value", "missing_forward"):
        result[mode] = binary_case(mode, "add")
    for operation in ("sub", "mul"):
        result[f"{operation}_subclass"] = binary_case("subclass_override", operation)
    for mode in ("bool_false", "bool_int", "bool_notimplemented", "bool_none_slot", "len_zero", "len_positive", "len_negative", "len_overflow", "len_float", "len_index", "index_nonint", "len_bool", "default", "instance_shadow"):
        result[mode] = truth_case(mode)
    events = []
    right = type("Right", (), {"__radd__": method(events, "right", "primitive-reflected")})
    result["primitive_reflected"] = observe(events, lambda: 3 + right())
    result["notimplemented_truth"] = observe(events, lambda: bool(NotImplemented))
    return result


def sha(path): return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/slots.json")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", DeprecationWarning)
        expected = oracle()
    process = subprocess.run([str(args.native_exe.resolve())], text=True, encoding="utf-8", capture_output=True, check=True, timeout=60)
    native = json.loads(process.stdout)
    differences = [key for key, value in expected.items() if native["observed"].get(key) != value]
    sources = [Path(__file__), ROOT / "web-compat-runtime/tests/support_slots.rs", ROOT / "web-compat-runtime/src/ops.rs", ROOT / "web-compat-runtime/src/protocol.rs", ROOT / "web-compat-runtime/src/value.rs"]
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version, NativeBinary=str(args.native_exe.resolve()), NativeBinarySha256=sha(args.native_exe), ABI=native["abi_fingerprint"], SourceSha256={str(path.relative_to(ROOT)).replace("\\", "/"): sha(path) for path in sources}, Passed=len(expected)-len(differences), Failed=len(differences), Differences=differences, CPython=expected, Native=native["observed"], NativeFrameworkExecutionDemonstrated=False, Scope="Finite native custom arithmetic/truth/length special-method subset", Sources=["https://raw.githubusercontent.com/python/cpython/v3.14.8/Objects/typeobject.c", "https://raw.githubusercontent.com/python/cpython/v3.14.8/Objects/abstract.c", "https://docs.python.org/3.14/reference/datamodel.html", "https://docs.python.org/3.14/builtins/constants.html"], Pending=["builtin type subclassing", "custom reflected-method equality comparison", "warnings for deprecated non-exact index returns", "in-place arithmetic slots", "full Python data model", "original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")
    print(f"Arithmetic/truth slot differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences: print(json.dumps({key: dict(expected=expected[key], native=native["observed"].get(key)) for key in differences}, ensure_ascii=False, indent=2))
    raise SystemExit(bool(differences))


if __name__ == "__main__": main()
