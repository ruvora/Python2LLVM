"""Compare actual AOT frame/traceback and locals-proxy behavior with CPython 3.14."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import traceback

ROOT = Path(__file__).resolve().parents[2]
FILENAME = "native_frames_fixture.py"


def execute(source, **extra):
    namespace = {"sys": sys, "__name__": "__main__", **extra}
    exec(compile(source, FILENAME, "exec"), namespace)
    return namespace


def chain(error, only=None):
    result = []
    current = error.__traceback__
    while current is not None:
        code = current.tb_frame.f_code
        if code.co_filename == FILENAME and (only is None or code.co_name == only):
            result.append([code.co_name, current.tb_lineno])
        current = current.tb_next
    return result


def oracle():
    result = {}
    ns = execute(
        "def capture():\n"
        " if False: early=0\n"
        " later=2; early=1; f=sys._getframe(); f.f_locals['extra']=3\n"
        " return f\n"
        "capture.__name__='renamed_function'; saved=capture()\n"
        "hidden_same=sys._getframe() is sys._getframe()\n"
        "pass\npass\n"
    )
    frame = ns["saved"]
    code = frame.f_code
    result["frame_code"] = dict(
        filename=code.co_filename, name=code.co_name, qualname=code.co_qualname,
        first=code.co_firstlineno, argcount=code.co_argcount,
        posonly=code.co_posonlyargcount, kwonly=code.co_kwonlyargcount,
        flags=code.co_flags, varnames=list(code.co_varnames),
        cellvars=list(code.co_cellvars), freevars=list(code.co_freevars), line=frame.f_lineno,
    )
    result["frame_back"] = dict(name=frame.f_back.f_code.co_name, line=frame.f_back.f_lineno)
    result["namespace_aliases"] = dict(
        globals=frame.f_globals is ns, module_locals=frame.f_back.f_locals is ns,
        hidden_same=ns["hidden_same"],
    )
    proxy = frame.f_locals
    result["fresh_proxy"] = proxy is not frame.f_locals
    initial = list(proxy.keys())
    iterator = iter(proxy)
    copied = proxy.copy()
    proxy["early"] = 9
    proxy[7] = "integer extra"
    proxy[None] = "none extra"
    result["proxy_keys"] = dict(initial=initial, iterated=list(iterator), after=["None" if key is None else str(key) for key in proxy.keys()])
    result["copy_and_live"] = dict(
        copied_early=copied["early"] == 1, live_early=proxy["early"] == 9,
        integer_extra=proxy[7] == "integer extra", none_extra=proxy[None] == "none extra",
    )
    try:
        del proxy["early"]
        fast_error = False
    except ValueError:
        fast_error = True
    del proxy[7]
    result["proxy_deletion"] = dict(fast_value_error=fast_error, extra_removed=7 not in proxy)
    try:
        proxy["missing"]
    except KeyError as error:
        result["missing_local"] = error.args[0]
    readonly = []
    for name in ("f_code", "f_globals", "f_locals", "f_back", "f_builtins"):
        try:
            setattr(frame, name, None)
            readonly.append(False)
        except AttributeError:
            readonly.append(True)
    result["frame_readonly"] = readonly
    try:
        frame.f_lineno = 42
        result["line_write_value_error"] = False
    except ValueError:
        result["line_write_value_error"] = True

    ns = execute(
        "def leaf():\n raise error\n"
        "def outer():\n leaf()\n"
        "try:\n outer()\n"
        "except ValueError:\n caught=error\n",
        error=ValueError("fixture"),
    )
    error = ns["caught"]
    tb = error.__traceback__
    result["traceback_chain"] = chain(error)
    result["traceback_snapshot"] = dict(tb_line=tb.tb_lineno, frame_line=tb.tb_frame.f_lineno, identity=error.__traceback__ is tb)
    result["rendered"] = "".join(traceback.format_exception(error))
    try:
        tb.tb_next = tb
        result["traceback_cycle_error"] = False
    except ValueError:
        result["traceback_cycle_error"] = True
    try:
        error.__traceback__ = 1
        result["traceback_invalid_type"] = False
    except TypeError:
        result["traceback_invalid_type"] = True

    ns = execute(
        "def owner():\n"
        " try: raise ValueError('fixture')\n"
        " except ValueError as error:\n"
        "  for i in range(2):\n"
        "   try: helper()\n"
        "   except ValueError: pass\n"
        "  return error\n"
        "\n\n"
        "def helper():\n raise\n"
        "caught=owner()\n"
    )
    result["bare_helper_repeated"] = chain(ns["caught"])
    for name, source in (
        ("explicit", "def explicit():\n try: raise error\n except ValueError:\n  raise error\n"),
        ("bare", "def bare():\n try: raise error\n except ValueError:\n  raise\n"),
        ("clear", "def clear():\n try: raise error\n finally:\n  error.__traceback__=None\n"),
    ):
        ns = execute(source, error=ValueError())
        try:
            ns[name]()
        except ValueError as error:
            result[f"raise_event_{name}"] = chain(error, name)
    ns = execute("def caught():\n try: raise error\n except ValueError:\n  return error.__traceback__.tb_next is None\n", error=ValueError())
    result["caught_no_caller"] = ns["caught"]()
    return result


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/frames.json")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    expected = oracle()
    environment = dict(os.environ, PATH="")
    process = subprocess.run([str(args.native_exe.resolve())], capture_output=True, text=True, encoding="utf-8", env=environment, check=True, timeout=60)
    native = json.loads(process.stdout)
    differences = [key for key, value in expected.items() if native["observed"].get(key) != value]
    sources = sorted((ROOT / "web-compat-runtime/src").rglob("*.rs")) + [Path(__file__), ROOT / "web-compat-runtime/tests/frames.rs", ROOT / "web-compat-runtime/examples/frames_corpus.rs", ROOT / "web-compat-runtime/build.rs", ROOT / "web-compat-runtime/Cargo.toml", ROOT / "Cargo.lock"]
    result = dict(
        SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version,
        NativeBinary=str(args.native_exe.resolve()), NativeBinarySha256=sha(args.native_exe),
        ABI=native["abi_fingerprint"], NativeEmptyPath=True,
        SourceSha256={str(path.relative_to(ROOT)).replace("\\", "/"): sha(path) for path in sources},
        Passed=len(expected)-len(differences), Failed=len(differences), Differences=differences,
        CPython=expected, Native=native["observed"], NativeFrameworkExecutionDemonstrated=False,
        Scope="Actual native source frames, code metadata, traceback propagation events and dict-backed FrameLocalsProxy",
        Sources=["https://github.com/python/cpython/blob/v3.14.8/Objects/frameobject.c", "https://github.com/python/cpython/blob/v3.14.8/Python/traceback.c", "https://github.com/python/cpython/blob/v3.14.8/Python/ceval.c"],
        Pending=["Python bytecode and instruction-index APIs", "trace/profile callbacks and frame line jumps", "optimized locals cell backend integration", "full original FastAPI/Django native execution"],
    )
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")
    print(f"Frame/traceback differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        print(json.dumps({key: dict(expected=expected[key], native=native["observed"].get(key)) for key in differences}, ensure_ascii=False, indent=2))
    raise SystemExit(bool(differences))


if __name__ == "__main__":
    main()
