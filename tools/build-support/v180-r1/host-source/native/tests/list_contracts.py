"""Check native-list ELF behavior against CPython and checked failures."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from textwrap import dedent


CASES = {
    "fixed": """
        a = [10, 20, 30]
        b = a
        b[-1] = 90
        print(a[True])
        print(a[-1])
        print(a is b)
        print(len(a))
    """,
    "grow-and-alias": """
        def update(a: list[int], b: list[int]) -> int:
            for i in range(129):
                a.append(i)
            return b[-1]

        a: list[int] = []
        b = a
        print(update(a, b))
        print(b.pop(False))
        print(a.pop())
        print(a is b)
        print(len(b))
    """,
    "independent-slices": """
        source = [10, 20, 30]
        copy = source[-20:2:1]
        copy[0] = 100
        print(source[0])
        print(copy[0])
        print(source[:] is source)
        empty = source[3:1]
        print(empty is source[9:20])
        print(len(empty))
    """,
    "reused-bounded-slice": """
        xs = [1, 2, 3, 4]
        for i in range(12):
            xs[0] = i
            ys = xs[:3]
            ys[0] = i + 10
            print(xs[0])
            print(ys[0])
        print(len(xs[1:1]))
    """,
    "float": """
        a: list[float] = [-0.0, float('nan')]
        a.append(1.5)
        print(a.pop() == 1.5)
        print(a[0] == 0.0)
        print(a[1] != a[1])
        a[0] += 1.5
        print(a[0] == 1.5)
    """,
    "bool": """
        a: list[bool] = [True, False]
        a.append(True)
        print(a[False])
        print(a[True])
        print(a.pop(False))
        print(a[-1:][0])
    """,
    "live-iteration": """
        a = [1, 2, 3]
        original = a
        for value in a:
            print(value)
            if value == 3:
                original.append(4)
                original.append(5)
                a = [99]
        print(a[0])
        print(len(original))
    """,
    "pop-iteration": """
        a = [0, 1, 2, 3]
        for value in a:
            print(value)
            if value == 0:
                a.pop(0)
    """,
    "range-bound-survives-shrink": """
        xs = [0, 1, 2]
        for i in range(len(xs)):
            print(xs[i])
            if i == 0:
                xs.pop()
    """,
    "returned-lists": """
        def build(x: int) -> list[int]:
            return [x, 2]

        def forward(xs: list[int]) -> list[int]:
            return xs

        result = forward(build(10))
        alias = forward(result)
        alias.append(3)
        print(alias is result)
        print(result.pop(0))
        print(result[-1])
    """,
    "contextual-empty": """
        def make() -> list[int]:
            return []

        def count(xs: list[int]) -> int:
            return len(xs)

        a = [1]
        a = []
        print(count([]))
        print(a is make())
    """,
    "reused-caller-slot": """
        def fresh(x: int) -> list[int]:
            return [x, 7]

        for i in range(20):
            xs = fresh(i)
            xs.append(20)
            print(xs[0] + xs[-1])
    """,
    "caller-provided-elements": """
        def fresh(x: int) -> list[int]:
            return [x, 7]

        for i in range(20):
            xs = fresh(i)
            xs[1] = 5
            print(xs[0] + xs[1])
    """,
    "shared-live-across-iterations": """
        def build(x: int) -> list[int]:
            return [x]

        current = build(100)
        previous = current
        for i in range(4):
            previous = current
            current = build(i)
            previous.append(10)
            print(previous[0])
            print(len(current))
            print(previous is not current)
        print(current[0])
        print(previous[-1])
    """,
    "reallocation-in-augmented-assignment": """
        def rhs(xs: list[int]) -> int:
            xs.append(3)
            print(10)
            return 10

        xs = [1, 2]
        xs[-1] += rhs(xs)
        print(xs[0])
        print(xs[1])
        print(xs[2])
    """,
    "augmented-shrink": """
        def rhs(xs: list[int]) -> int:
            xs.pop()
            print(19)
            return 10

        xs = [1, 2]
        xs[1] += rhs(xs)
    """,
    "first-read-before-rhs": """
        def rhs(xs: list[int]) -> int:
            print(19)
            xs.append(10)
            return 10

        xs = [1, 2]
        xs[100] += rhs(xs)
    """,
    "empty-pop": """
        xs: list[int] = []
        xs.pop()
    """,
    "minimum-index": """
        xs = [1, 2]
        print(xs[-9223372036854775808])
    """,
    "maximum-index": """
        xs = [1, 2]
        print(xs[9223372036854775807])
    """,
    "zero-slice-step": """
        xs = [1, 2]
        print(len(xs[::0]))
    """,
}

REJECTS = {
    "mixed-literal": "xs = [1, True]\n",
    "float-append-int": "xs = [1.5]\nxs.append(1)\n",
    "wrong-argument": "def f(xs: list[int]) -> int:\n    return xs[0]\nprint(f([False]))\n",
    "scalar-identity": "xs = [1]\nprint(xs[0] is xs[0])\n",
    "non-unit-slice": "xs = [1, 2]\nprint(len(xs[::2]))\n",
}


def run(command):
    return subprocess.run(command, text=True, capture_output=True, timeout=45)


def behavior(process):
    error = re.search(r"\b(IndexError|ValueError|MemoryError|NativeListSizeLimit)\b", process.stderr)
    return [process.returncode, process.stdout, error[0] if error else ""]


def compare(output, compiler, asan):
    expected = json.loads((output / "cpython.json").read_text())["cases"]
    claims = []
    support = output / "sanitized-list-support.o"
    if asan:
        source = Path(__file__).resolve().parent.parent / "src/backend/list_support.c"
        subprocess.run(["cc", "-O1", "-g", "-fsanitize=address,undefined", "-c", source, "-o", support], check=True)
    for name in CASES:
        for mode in ("-O0", "-O2"):
            source, binary = output / f"{name}.py", output / (name + mode)
            compiled = run([compiler, "build", source, mode, "-o", binary])
            assert compiled.returncode == 0, (name, mode, compiled.stderr)
            process = run([binary])
            assert behavior(process) == expected[name], (name, mode, process, expected[name])
            if asan:
                instrumented = binary.with_suffix(".asan.ll")
                original = Path(f"{binary}.opt.ll").read_text()
                marked, count = re.subn(r"^(define .*) \{$", r"\1 sanitize_address {", original, flags=re.MULTILINE)
                assert count, name
                instrumented.write_text(marked)
                obj, app = binary.with_suffix(".asan.o"), binary.with_suffix(".asan")
                bitcode = instrumented.with_suffix(".bc")
                subprocess.run(["opt-19", "-passes=asan,verify", instrumented, "-o", bitcode], check=True)
                subprocess.run(["llc-19", "-filetype=obj", bitcode, "-o", obj], check=True)
                subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", obj, support, "-o", app], check=True)
                options = dict(os.environ, ASAN_OPTIONS="detect_leaks=1:halt_on_error=1", UBSAN_OPTIONS="halt_on_error=1")
                checked = subprocess.run([app], text=True, capture_output=True, timeout=45, env=options)
                assert behavior(checked) == expected[name] and "Sanitizer" not in checked.stderr, (name, mode, checked)
                assert "runtime error:" not in checked.stderr, checked.stderr
            claims.append([name, mode, behavior(process)])
    for name in REJECTS:
        rejected = run([compiler, "check", output / f"{name}.py"])
        assert rejected.returncode != 0 and "panic" not in rejected.stderr, (name, rejected)
    sha = hashlib.sha256(compiler.read_bytes()).hexdigest()
    result = {"compiler_sha256": sha, "checked": claims, "negative": list(REJECTS), "sanitized": asan}
    (output / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(f"{len(claims)} differential executions and {len(REJECTS)} compile-time diagnostics passed; sanitizer={asan}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--asan", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.compiler:
        compare(output, args.compiler.resolve(), args.asan)
        return
    assert sys.version_info[:3] == (3, 14, 8), sys.version
    for name, source in (CASES | REJECTS).items():
        (output / f"{name}.py").write_text(dedent(source).lstrip())
    reference = {name: behavior(run([sys.executable, "-I", output / f"{name}.py"])) for name in CASES}
    (output / "cpython.json").write_text(json.dumps({"python": "3.14.8", "cases": reference}, indent=2) + "\n")


if __name__ == "__main__":
    main()
