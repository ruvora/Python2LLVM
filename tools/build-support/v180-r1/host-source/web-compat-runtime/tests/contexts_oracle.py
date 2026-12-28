"""Compare native synchronous context-manager cleanup with actual CPython with statements."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def observe(mode, truth, exception, descriptors):
    events = []
    body_error = ValueError("body")
    exit_error = TypeError("exit")
    recorded = {}

    class Truth:
        def __bool__(self):
            events.append("bool")
            recorded["bool_active"] = sys.exception()
            if mode == "bool-error":
                raise exit_error
            return truth

    def enter(*args):
        events.append("enter")
        if mode == "enter-error":
            raise exit_error
        if mode == "mutate-exit":
            C.__exit__ = None
        value = ["entered"]
        recorded["entered"] = value
        return value

    def exit(*args):
        events.append("exit")
        triple = args[-3:]
        recorded["triple"] = [triple[0] is ValueError, triple[1] is body_error, triple[2] is not None and triple[2] is body_error.__traceback__] if exception else [triple == (None, None, None)]
        recorded["active"] = sys.exception()
        if mode == "exit-error":
            raise exit_error
        if mode == "bare":
            raise
        return Truth()

    class Descriptor:
        def __init__(self, name, target):
            self.name, self.target = name, target

        def __get__(self, instance, owner):
            events.append("get " + self.name)
            return self.target

    C = type("C", (), {"__enter__": Descriptor("enter", enter) if descriptors else enter, "__exit__": Descriptor("exit", exit) if descriptors else exit})

    def run():
        with C() as entered:
            if exception:
                raise body_error
            return 42

    caught = None
    try:
        value = run()
        flow = "return" if value == 42 else "next"
    except (ValueError, TypeError) as error:
        caught = error
        flow = "body" if error is body_error else "exit"
    if mode == "enter-error":
        return dict(events=events, enter_error_identity=caught is exit_error)
    return dict(events=events, flow=flow, entered_alive=recorded["entered"] == ["entered"], triple=recorded["triple"], active_body=recorded["active"] is (body_error if exception else None), active_restored=sys.exception() is None, new_error_context=exit_error.__context__ is body_error if flow == "exit" else False)


def oracle():
    return {name: observe(mode, truth, exception, descriptors) for name, mode, truth, exception, descriptors in (
        ("descriptor_order", "normal", False, False, True), ("normal_no_truth", "normal", True, False, False),
        ("propagate", "normal", False, True, False), ("suppress", "normal", True, True, False),
        ("exit_raises", "exit-error", False, True, False), ("truth_raises", "bool-error", False, True, False),
        ("bare_exit", "bare", False, True, False), ("saved_exit", "mutate-exit", False, False, False),
        ("enter_failure", "enter-error", False, False, False),
    )}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/contexts.json")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    expected = oracle()
    process = subprocess.run([str(args.native_exe.resolve())], env=dict(os.environ, PATH=""), capture_output=True, text=True, encoding="utf-8", check=True, timeout=60)
    native = json.loads(process.stdout)
    differences = [key for key, value in expected.items() if native["observed"].get(key) != value]
    sources = sorted((ROOT / "web-compat-runtime/src").rglob("*.rs")) + [Path(__file__), ROOT / "web-compat-runtime/tests/contexts.rs", ROOT / "web-compat-runtime/examples/contexts_corpus.rs", ROOT / "web-compat-runtime/build.rs", ROOT / "web-compat-runtime/Cargo.toml", ROOT / "Cargo.lock"]
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version, NativeBinary=str(args.native_exe.resolve()), NativeBinarySha256=sha(args.native_exe), ABI=native["abi_fingerprint"], NativeEmptyPath=True, SourceSha256={str(path.relative_to(ROOT)).replace("\\", "/"): sha(path) for path in sources}, Passed=len(expected)-len(differences), Failed=len(differences), Differences=differences, CPython=expected, Native=native["observed"], NativeFrameworkExecutionDemonstrated=False, Scope="Synchronous with: descriptor binding order, saved exit identity, entered/rooted values, actual exception triple, active exception scope, suppression and replacement errors", Sources=["https://github.com/python/cpython/blob/v3.14.8/Python/codegen.c", "https://github.com/python/cpython/blob/v3.14.8/Python/bytecodes.c", "https://github.com/python/cpython/blob/v3.14.8/Python/ceval.c"], Pending=["async with and await protocol", "full original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")
    print(f"Context-manager differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        print(json.dumps({key: dict(expected=expected[key], native=native["observed"].get(key)) for key in differences}, ensure_ascii=False, indent=2))
    raise SystemExit(bool(differences))


if __name__ == "__main__":
    main()
