"""Run the native compiler contracts on Linux, or record CPython 3.14.8 outputs."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from textwrap import dedent


RECORD = """\
class Counter:
    count: int
    def __init__(self, count: int) -> None:
        self.count = count
"""

SUPPORTED = {
    "empty": ("pass\n", [b""]),
    "native-input": ("def add(a: int, b: int) -> int:\n    return a + b\nprint(add(int(input()), 2))\n", [b"40\n", b"-7\n", b"+25\n"]),
    "floordiv": ("a = int(input())\nb = int(input())\nprint(a // b)\nprint(a % b)\n", [b"-7\n3\n", b"7\n-3\n", b"-7\n-3\n", b"7\n3\n", b"-9223372036854775808\n3\n"]),
    "min-modulo": ("print(-9223372036854775808 % -1)\n", [b""]),
    "short-circuit": (dedent("""\
        def fail() -> bool:
            print(888)
            return (1 // 0) == 5
        print(True or fail())
        print(False and fail())
        print(True and False or True)
        """), [b""]),
    "argument-order": (dedent("""\
        def echo(a: int) -> int:
            print(a)
            return a
        def add(a: int, b: int) -> int:
            return a + b
        print(add(echo(10), echo(20)))
        """), [b""]),
    "float-order": (dedent("""\
        n = float('nan')
        z = -0.0
        print(n == n)
        print(n != n)
        print(n < 4.0)
        print(not n)
        print(not z)
        print(z == 0.0)
        print(float('inf') > 1.0)
        print((9 / 2) == 4.5)
        if n:
            print(12)
        """), [b""]),
    "loops": (dedent("""\
        i = 99
        for i in range(int(input())):
            print(i)
            if i == 0:
                i = 100
                continue
            if i == 2:
                i = 300
                break
            i = 200
        print(i)
        j = 0
        while j < 4:
            j += 1
            if j == 2:
                continue
            print(j)
        """), [b"0\n", b"-1\n", b"1\n", b"10\n"]),
    "tuple": ("def pair(a: int, b: bool) -> tuple[int, bool]:\n    return (a, b)\nx = pair(12, True)\nprint(x[-1])\nprint(x[0])\n", [b""]),
    "record-alias": (RECORD + dedent("""\
        def update(a: Counter, b: Counter) -> None:
            a.count = 10
            b.count += 1
        record = Counter(0)
        update(record, record)
        print(record.count)
        """), [b""]),
    "record-return-identity": (RECORD + dedent("""\
        def make(value: int) -> Counter:
            return Counter(value)
        def forward(value: Counter) -> Counter:
            return value
        original = make(7)
        alias = forward(original)
        print(alias is original)
        original = make(100)
        alias.count += 1
        print(alias.count)
        print(original.count)
        print(alias is not original)
        temporary = forward(make(9))
        print(temporary.count)
        """), [b""]),
    "record-return-branches": (RECORD + dedent("""\
        def make(value: int) -> Counter:
            if value:
                return Counter(value)
            return Counter(10)
        def forward_new(value: int) -> Counter:
            return make(value)
        left = forward_new(int(input()))
        right = forward_new(42)
        print(left is not right)
        print(left.count)
        print(right.count)
        """), [b"0\n", b"19\n"]),
    "record-return-owned": (RECORD + dedent("""\
        def choose(left: bool) -> Counter:
            first = Counter(1)
            second = Counter(2)
            if left:
                return first
            return second
        a = choose(int(input()) != 0)
        b = choose(False)
        print(a is not b)
        print(a.count)
        print(b.count)
        """), [b"0\n", b"1\n"]),
    "record-return-recycled-slot": (RECORD + dedent("""\
        def make(value: int) -> Counter:
            return Counter(value)
        total = 0
        for i in range(int(input())):
            current = make(i)
            total += current.count
        print(total)
        """), [b"0\n", b"40\n"]),
    "record-loop-shared": (RECORD + dedent("""\
        def make(value: int) -> Counter:
            return Counter(value)
        def borrow(value: Counter) -> Counter:
            return value
        last = make(-1)
        held = last
        for i in range(int(input())):
            current = borrow(make(i))
            if current is last:
                print(-99)
            held = last
            last = current
        print(held.count)
        print(last.count)
        """), [b"0\n", b"1\n", b"40\n"]),
    "conditional-alias": (RECORD + dedent("""\
        a = Counter(1)
        b = Counter(2)
        if int(input()):
            chosen = a
        else:
            chosen = b
        chosen.count = 100
        print(a.count)
        print(b.count)
        """), [b"0\n", b"1\n"]),
    "record-reuse": (RECORD + dedent("""\
        total = 0
        for i in range(int(input())):
            item = Counter(i)
            reply: dict[str, int] = {'value': item.count, 'two': 2}
            total += reply['value'] + reply['two']
        print(total)
        """), [b"0\n", b"10\n", b"100\n"]),
    "subset-range": ("x = 21\nif True:\n    y = 7\nelse:\n    y = 7\nprint((x + y) * 3)\n", [b""]),
    "subset-known-call": ("def add(a: int, b: int) -> int:\n    return a + b\nprint(add(1, 2))\n", [b""]),
    "subset-range-call": (dedent("""\
        def increment(value: int) -> int:
            return value + 1
        def visit(stop: int) -> None:
            for i in range(stop):
                if i < 3:
                    print(increment(i))
        visit(0)
        visit(1)
        visit(5)
        """), [b""]),
    "subset-return-ranges": (dedent("""\
        def pick(first: bool) -> int:
            if first:
                return -8
            return 9
        def scale(value: int) -> int:
            return -value * 3
        print(scale(pick(True)))
        print(scale(pick(False)))
        """), [b""]),
    "subset-while-induction": (dedent("""\
        def walk(stop: int) -> None:
            i = 0
            while i < stop:
                i += 1
                if i < 3:
                    continue
                print(i)
                if i > 5:
                    break
        walk(0)
        walk(2)
        walk(10)
        """), [b""]),
    "subset-divide-arguments": ("def divide(a: int, b: int) -> float:\n    return a / b\nprint(divide(5, 2) == 2.5)\nprint(divide(-5, 2) == -2.5)\n", [b""]),
    "subset-floor-arguments": ("def divide(a: int, b: int) -> int:\n    return a // b\nprint(divide(-7, 3))\nprint(divide(7, -3))\n", [b""]),
    "subset-nested-cursor": (dedent("""\
        def walk(n: int) -> None:
            for i in range(n):
                for j in range(i):
                    if j == 0:
                        continue
                    print(j + 1)
        walk(5)
        """), [b""]),
    "aliased-effectful-infallible-call": (RECORD + dedent("""\
        def write(a: Counter, b: Counter) -> None:
            a.count = 7
            b.count = 19
        item = Counter(0)
        write(item, item)
        print(item.count)
        """), [b""]),
}

ERRORS = {
    "intermediate-overflow": ("print(7)\nx = (9223372036854775807 + 1) - 1\nprint(x)\n", b"", "NativeIntegerRange", "7\n"),
    "outside-literal": ("print(9223372036854775808)\n", b"", "NativeIntegerRange", ""),
    "divide-min": ("print(-9223372036854775808 // -1)\n", b"", "NativeIntegerRange", ""),
    "integer-zero": ("print(4 // 0)\n", b"", "ZeroDivisionError", ""),
    "negative-float-zero": ("print((1.0 / -0.0) == 0.0)\n", b"", "ZeroDivisionError", ""),
    "index-error": ("t = (5, 6)\nprint(t[-4])\n", b"", "IndexError", ""),
    "eof": ("print(int(input()))\n", b"", "EOFError", ""),
    "bad-input": ("print(int(input()))\n", b" 7\n", "NativeInputFormat", ""),
    "bad-input-underscore": ("print(int(input()))\n", b"1_000\n", "NativeInputFormat", ""),
    "bad-input-crlf": ("print(int(input()))\n", b"10\r\n", "NativeInputFormat", ""),
    "bad-input-unicode": ("print(int(input()))\n", "１２\n".encode(), "NativeInputFormat", ""),
    "sign-without-digit": ("print(int(input()))\n", b"-\n", "NativeInputFormat", ""),
    "bad-input-after-overflow": ("print(int(input()))\n", b"92233720368547758081234x\n", "NativeInputFormat", ""),
    "input-overflow": ("print(int(input()))\n", b"9223372036854775808\n", "NativeIntegerRange", ""),
    "input-min": ("print(int(input()) // -1)\n", b"-9223372036854775808\n", "NativeIntegerRange", ""),
    "nested-arithmetic-fault": ("def step(x: int) -> int:\n    if x > 0:\n        return x + 1\n    return x - 1\ndef run(x: int) -> int:\n    value = step(x)\n    print(value)\n    return value + 2\nprint(run(int(input())))\n", b"9223372036854775807\n", "NativeIntegerRange", ""),
    "reachable-overflow-call": ("def increase(x: int) -> int:\n    return x + 1\nprint(increase(2))\nprint(increase(9223372036854775807))\n", b"", "NativeIntegerRange", "3\n"),
    "subset-fallible-numeric-call": ("def divide(a: int, b: int) -> int:\n    return a // b\nprint(divide(21, 3))\nprint(divide(1, 0))\n", b"", "ZeroDivisionError", "7\n"),
}

REJECTED = {
    "whole-function-scope": ("x = 10\ndef calculate() -> None:\n    print(x)\n    x = 20\ncalculate()\n", "PossiblyUnbound"),
    "early-call": ("run()\ndef run() -> None:\n    pass\n", "DynamicBinding"),
    "unbound-loop-target": ("for i in range(0):\n    pass\nprint(i)\n", "PossiblyUnbound"),
    "loop-else": ("while False:\n    pass\nelse:\n    print(42)\n", "UnsupportedSyntax"),
    "subset-widened-call-site": ("def add(a: int, b: int) -> int:\n    return a + b\nprint(add(1, 2))\nprint(add(9223372036854775807, 1))\n", "IntegerRangeUnproven"),
    "subset-inexact-division": ("def divide(a: int) -> float:\n    return a / 3\nprint(divide(9007199254740993) > 0.0)\n", "IntegerRangeUnproven"),
    "subset-reassigned-guarded-slot": ("def guard(a: int) -> int:\n    if a < 5:\n        a = 9223372036854775807\n        return a + 1\n    return 0\nprint(guard(1))\n", "IntegerRangeUnproven"),
    "subset-floor-min": ("def divide(a: int, b: int) -> int:\n    return a // b\nprint(divide(-9223372036854775808, -1))\n", "IntegerRangeUnproven"),
    "subset-overwritten-loop-target": ("for i in range(2):\n    i = 9223372036854775807\n    print(i + 1)\n", "IntegerRangeUnproven"),
    "mixed-number": ("print(1 == 1.0)\n", "RepresentationConflict"),
    "observable-annotation": ("def test(a: make_type()) -> None:\n    pass\n", "UnsupportedSyntax"),
    "loop-carried-record": (RECORD + "previous = Counter(0)\nfor i in range(10):\n    current = Counter(i)\n    previous = current\nprint(previous.count)\n", "RecordLiveAcrossIteration"),
    "mixed-record-return-escape": (RECORD + "def f(a: Counter, use_alias: bool) -> Counter:\n    if use_alias:\n        return a\n    return Counter(9)\n", "ObjectEscape"),
    "different-borrowed-return-escape": (RECORD + "def f(a: Counter, b: Counter, flag: bool) -> Counter:\n    if flag:\n        return a\n    return b\n", "ObjectEscape"),
    "tuple-reference": (RECORD + "obj = Counter(1)\nt = (obj,)\n", "TupleReferenceOrIdentity"),
    "no-implicit-bridge": ("print(__pyrustc_bridge_roundtrip(2))\n", "DynamicBinding"),
}


def call(command, data=b""):
    return subprocess.run(command, input=data, capture_output=True, timeout=120)


def language(name):
    return "python-subset" if name.startswith("subset-") else "native"


def write_cases(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for group in (SUPPORTED, ERRORS, REJECTED):
        for name, (source, *_) in group.items():
            (folder / (name + ".py")).write_text(source, encoding="utf-8")


def reference(folder):
    assert sys.version_info[:3] == (3, 14, 8), sys.version
    expected = {}
    for name, (_, inputs) in SUPPORTED.items():
        expected[name] = []
        for data in inputs:
            result = call([sys.executable, "-I", "-B", folder / (name + ".py")], data)
            assert result.returncode == 0, (name, result.stderr)
            expected[name].append(result.stdout.decode())
    (folder / "reference.json").write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8")


def applications(folder, compiler, archive):
    assert not any(Path(p, "rustc").is_file() for p in os.environ["PATH"].split(":"))
    expected = json.loads((folder / "reference.json").read_text())
    results = []
    for opt in ("-O0", "-O2"):
        for name, (_, inputs) in SUPPORTED.items():
            binary = folder / (name + opt)
            mode = language(name)
            built = call([compiler, "build", folder / (name + ".py"), opt, f"--language={mode}", "-o", binary])
            assert built.returncode == 0, (name, opt, built.stderr.decode())
            dependencies = call(["readelf", "-d", binary]).stdout.decode()
            assert re.findall(r"Shared library: \[([^]]+)\]", dependencies) == ["libc.so.6"], (name, dependencies)
            metadata = json.loads(Path(str(binary) + ".json").read_text())
            assert metadata["runtime_services"] == [] and metadata["language"] == mode, name
            if name == "loops":
                llvm = Path(str(binary) + ".opt.ll").read_text()
                assert ('!"llvm.loop.align", i32 64' in llvm) == (opt == "-O2")
            if name == "subset-range-call":
                stats = metadata["analysis"]
                assert stats["proved_obligations"] >= 2 and stats["eliminated_overflow_checks"] >= 2, stats
                assert stats["eliminated_call_checks"] >= 1 and not stats["budget_exhausted"], stats
            if name == "aliased-effectful-infallible-call":
                mir = Path(str(binary) + ".mir").read_text()
                assert "MustAlias" in mir and "record_writes" in mir, mir
            symbols = call(["nm", binary]).stdout.decode()
            assert not re.search(r"pyr_v1_|pyrustc_web_compat|rustc_driver", symbols), name
            for data, want in zip(inputs, expected[name]):
                result = call([binary], data)
                assert (result.returncode, result.stdout.decode()) == (0, want), (name, opt, data, result)
            results.append({"case": name, "optimization": opt, "inputs": len(inputs), "runtime_services": [],
                            "analysis": metadata["analysis"]})
        for name, (_, data, error, output) in ERRORS.items():
            binary = folder / (name + opt)
            built = call([compiler, "build", folder / (name + ".py"), opt, f"--language={language(name)}", "-o", binary])
            assert built.returncode == 0, (name, opt, built.stderr.decode())
            result = call([binary], data)
            assert (result.returncode, result.stdout.decode()) == (1, output) and error.encode() in result.stderr, (name, result)
            results.append({"case": name, "optimization": opt, "diagnostic": error})
    for name, (_, error) in REJECTED.items():
        mode = language(name)
        result = call([compiler, "check", folder / (name + ".py"), f"--language={mode}"])
        assert result.returncode != 0 and error.encode() in result.stderr, (name, result)
        results.append({"case": name, "diagnostic": result.stderr.decode().strip()})
    if archive:
        dead = folder / "bridge-unused.py"
        dead.write_text("def never_called() -> int:\n    return __pyrustc_bridge_roundtrip(11)\nprint(4)\n", encoding="utf-8")
        detached = folder / "bridge-unused"
        built = call([compiler, "build", dead, "-O0", "--test-runtime-bridge", folder / "missing-archive.a", "-o", detached])
        assert built.returncode == 0, built.stderr.decode()
        assert json.loads(Path(str(detached) + ".json").read_text())["runtime_services"] == []
        assert call([detached]).stdout == b"4\n"
        results.append({"case": dead.stem, "runtime_services": []})
        for action in ("roundtrip", "stale"):
            source = folder / f"bridge-{action}.py"
            source.write_text(f"print(__pyrustc_bridge_{action}(int(input())))\n", encoding="utf-8")
            output = folder / f"bridge-{action}"
            trace = folder / f"bridge-{action}.trace"
            built = call(["strace", "-f", "-e", "execve", "-o", trace, compiler, "build", source,
                          "--test-runtime-bridge", archive, "-o", output])
            assert built.returncode == 0, built.stderr.decode()
            assert "rustc\"" not in trace.read_text(), "rustc called while building bridge application"
            llvm = Path(str(output) + ".ll").read_text()
            for symbol in ("open", "box_i64", "unbox_i64", "release", "close", "test_collect"):
                assert re.search(rf"call .*@pyr_v1_{symbol}\(", llvm), symbol
            metadata = json.loads(Path(str(output) + ".json").read_text())
            assert metadata["runtime_services"] == ["CompatBridge@1 (test fixture)"]
            result = call([output], b"73\n")
            if action == "roundtrip": assert (result.returncode, result.stdout) == (0, b"73\n"), result
            else: assert result.returncode == 1 and b"NativeBridgeError" in result.stderr, result
            results.append({"case": source.stem, "status": result.returncode, "runtime_services": metadata["runtime_services"]})
    (folder / "results.json").write_text(json.dumps({"passed": True, "cases": results}, indent=2) + "\n", encoding="utf-8")
    print(f"{len(results)} contract cases passed")


def sanitized_applications(folder, archive):
    output = folder / "asan"
    output.mkdir(exist_ok=True)
    reference = json.loads((folder / "reference.json").read_text())
    options = dict(os.environ, ASAN_OPTIONS="abort_on_error=1:detect_leaks=1:detect_stack_use_after_return=1")
    sources = {}
    for optimization in ("-O0", "-O2"):
        for name, (_, inputs) in SUPPORTED.items():
            sources[name + optimization] = [(data, 0, text, "") for data, text in zip(inputs, reference[name])]
        for name, (_, data, error, text) in ERRORS.items():
            sources[name + optimization] = [(data, 1, text, error)]
    if archive:
        sources["bridge-roundtrip"] = [(b"73\n", 0, "73\n", "")]
        sources["bridge-stale"] = [(b"73\n", 1, "", "NativeBridgeError")]
    runs = 0
    for case, inputs in sources.items():
        original = (folder / f"{case}.opt.ll").read_text()
        marked, functions = re.subn(r"^(define .*) \{$", r"\1 sanitize_address {", original, flags=re.MULTILINE)
        assert functions, case
        llvm, bitcode, obj, app = [output / f"{case}{ext}" for ext in (".ll", ".bc", ".o", "")]
        llvm.write_text(marked)
        subprocess.run(["opt-19", "-passes=asan,verify", llvm, "-o", bitcode], check=True)
        subprocess.run(["llc-19", "-O0", "-filetype=obj", bitcode, "-o", obj], check=True)
        dependencies = [archive, "-ldl", "-lpthread", "-lm", "-lrt", "-lutil"] if case.startswith("bridge-") else []
        subprocess.run(["cc", "-no-pie", "-fsanitize=address", obj, *dependencies, "-o", app], check=True)
        for data, status, text, error in inputs:
            process = subprocess.run([app.resolve()], input=data, capture_output=True, timeout=20, env=options)
            assert (process.returncode, process.stdout.decode()) == (status, text), (case, process)
            assert error.encode() in process.stderr and b"Sanitizer" not in process.stderr, (case, process.stderr)
            runs += 1
    result = {"instrumentation": "LLVM AddressSanitizer on generated IR, LeakSanitizer at process exit",
              "elf_count": len(sources), "runs": runs, "rust_archive_instrumented": False, "passed": True}
    (output / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"{runs} instrumented runs passed across {len(sources)} ELFs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--asan", action="store_true", help="Instrument LLVM IR from an earlier contract run")
    settings = parser.parse_args()
    if settings.asan:
        sanitized_applications(settings.output, settings.archive.resolve() if settings.archive else None)
    elif settings.compiler:
        write_cases(settings.output)
        applications(settings.output, settings.compiler.resolve(), settings.archive.resolve() if settings.archive else None)
    else:
        write_cases(settings.output)
        reference(settings.output)
