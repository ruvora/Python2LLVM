"""Record CPython strings or check V163 output, ownership and native failures."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from itertools import product
from textwrap import dedent

from memory_paths import WRAPPER


CASES = {
    "unicode": (r'''
        print("A한🙂\0B")
        print(len("A한🙂\0B"))
        print(len("e\u0301"))
        print("é" == "e\u0301")
        print(len("👨‍👩‍👧‍👦"))
        print("\uFFFD" "\U0001F600")
        print(r"\uD800")
        print("\\uD800")
        print("""한글
        é""")
        ''', [b""]),
    "comparison": ('''
        value = "āA🙂"
        print(value[1:2] == "A")
        print(value[1] != "a")
        print("Ā" > "ÿ")
        print("A" < "Aa")
        print("한글" <= "한글")
        print("🙂" >= "한")
        print(len(value[1]))
        print(value[True])
        ''', [b""]),
    "owned-borrowed": ('''
        def forward(s: str) -> str:
            return s
        def clipped(s: str) -> str:
            return s[-3:-1]
        def make(s: str, n: int) -> str:
            if n > 0:
                return "default"
            return s + "끝"
        flag = int(input())
        original = make("A한🙂", flag)
        value = clipped(forward(original + "!?"))
        original = "other"
        print(value)
        print(original)
        ''', [b"0\n", b"1\n"]),
    "rebinding-in-loop": ('''
        def append(s: str) -> str:
            return s + "à"
        n = int(input())
        item = "한"
        for i in range(n):
            item = append(item)
        print(item)
        ''', [b"0\n", b"1\n", b"15\n"]),
    "slice": ('''
        low = int(input())
        high = int(input())
        value = "A한🙂é"
        print(value[low:high:1])
        print(value[None:None:None])
        print(value[True:])
        print(value[:False])
        ''', [b"-3\n3\n", b"-9223372036854775808\n9223372036854775807\n", b"3\n1\n"]),
    "static-borrow": ('''
        def head(s: str) -> str:
            return s[0:1]
        def literal() -> str:
            return "한" + "글"
        value = head(literal() + "")
        if value:
            print(value)
        print(not "")
        ''', [b""]),
    "len-shadow": ('''
        def len(s: str) -> int:
            return 42
        print(len("abc"))
        ''', [b""]),
    "compact-return": ('''
        def compact(s: str) -> str:
            value = s + "🙂"
            return value[1:2]
        print(compact("한abc"))
        ''', [b""]),
    "owned-empty-window": ('''
        def suffix(s: str, start: int) -> str:
            value = s + "!"
            window = value[start:]
            return window
        value = suffix("한🙂", int(input()))
        print(len(value))
        print(value)
        ''', [b"1\n", b"3\n", b"100\n"]),
    "literal-length-only": ('''
        def literal() -> str:
            return "한" + "글"
        print(len(literal() + ""))
        ''', [b""]),
    "boundary-matrix": ('''
        start = int(input())
        stop = int(input())
        text = "AÿĀ한🙂é\\0"
        left = text[start:stop]
        right = text[:stop] + text[start:]
        print(left)
        print(len(left))
        print(left == right)
        print(left < right)
        print(left >= right)
        ''', [f"{start}\n{stop}\n".encode() for start, stop in product((-9, -1, 0, 1, 7, 9), repeat=2)]),
}

BAD = {
    "high-surrogate": (r'print("\ud800")', "E1631 SurrogateEscape"),
    "low-surrogate": (r'print("\U0000DFFF")', "E1631 SurrogateEscape"),
    "surrogate-pair": (r'print("\uD83D" "\uDE00")', "E1631 SurrogateEscape"),
    "mixed-borrow": ('''def choose(s: str, q: bool) -> str:
    if q:
        return s
    return s + "!"
print(choose("x", True))''', "E1632 StringLifetime"),
    "str-is": ('print("a" is "a")', "UnsupportedSyntax"),
    "prior-alias-on-reuse": (dedent('''\
        n = int(input())
        value = "a"
        alias = value
        for i in range(n):
            alias = value
            value += "x"
            print(alias)
        '''), "E1632 StringLifetime"),
}

ERRORS = {
    "extreme-index": ('print("한🙂"[int(input())])\n', b"-9223372036854775808\n", b"", "IndexError"),
    "positive-index": ('print("한🙂"[int(input())])\n', b"9223372036854775807\n", b"", "IndexError"),
    "empty-index": ('print(""[-1])\n', b"", b"", "IndexError"),
    "step-zero": ('print("before")\nprint("한🙂"[0:2:0])\n', b"", b"before\n", "ValueError"),
}

OWNED = dedent('''\
    def allocations(s: str) -> str:
        first = s + "α"
        print(100)
        return first + "β"
    print(allocations("x"))
    ''')

INDEXED = (
    "seed = " + repr("A한🙂é" * 190) + "\n" + dedent('''\
        n = int(input())
        value = seed + "!"
        hits = 0
        for i in range(n):
            if value[(i * 67) % len(value)] == "🙂":
                hits += 1
        print(hits)
        print(value[126:140][1:7])
        print(value[10000:])
        '''))

STATIC_INDEXED = (
    "seed = " + repr("AB🙂é" * 190) + "\n" + dedent('''\
        def tail(s: str) -> str:
            return s[63:130][1:]
        def pick(s: str, flag: bool) -> str:
            if flag:
                return "한글"
            return s + "\0!"
        n = int(input())
        hits = 0
        for i in range(n):
            if seed[(i * 63) % len(seed)] == "🙂":
                hits += 1
        print(hits)
        print(pick(tail(seed), n > 50))
        '''))

CASES["dynamic-indexed"] = (INDEXED, [b"0\n", b"100\n", b"1024\n"])
CASES["static-indexed"] = (STATIC_INDEXED.replace("\0", r"\0"), [b"16\n", b"120\n"])
CASES["sequential-cursor"] = (
    "seed = " + repr("AB🙂é" * 190) + "\n" + dedent('''\
        limit = int(input())
        for iteration in range(2):
            for i in range(limit):
                if i % 3 != 0:
                    print(seed[i])
        '''),
    [b"0\n", b"8\n", b"73\n"],
)


def run(command, data=b"", env=None):
    return subprocess.run(command, input=data, capture_output=True, env=env, timeout=25)


def checked(command):
    result = run(command)
    assert result.returncode == 0, (command, result.stderr)
    return result


def instrument(folder, elf, helper, wrapper=None):
    ir = Path(f"{elf}.opt.ll").read_text()
    marked = re.sub(r"^(define .*) \{$", r"\1 sanitize_address {", ir, flags=re.MULTILINE)
    path = folder / f"{elf.name}-asan"
    llvm, bitcode, obj = (Path(f"{path}{suffix}") for suffix in (".ll", ".bc", ".o"))
    llvm.write_text(marked)
    checked(["opt-19", "-passes=asan,verify", llvm, "-o", bitcode])
    checked(["llc-19", "-O0", "-filetype=obj", bitcode, "-o", obj])
    dependencies = [helper] if Path(f"{elf}.string.o").exists() else []
    allocator = [wrapper, "-Wl,--wrap=malloc,--wrap=free"] if wrapper else []
    checked(["cc", "-no-pie", "-fsanitize=address,undefined", obj, *dependencies, *allocator, "-o", path])
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--asan", action="store_true")
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    reference_path = folder / "reference.json"
    if options.compiler is None:
        assert sys.version_info[:3] == (3, 14, 8), sys.version
        expected = {}
        for name, (body, data) in CASES.items():
            source = folder / f"{name}.py"
            source.write_text(dedent(body), encoding="utf-8")
            expected[name] = []
            for item in data:
                result = run([sys.executable, "-I", source], item)
                assert result.returncode == 0, result
                expected[name].append(result.stdout.hex())
        reference_path.write_text(json.dumps(expected, indent=2) + "\n")
        return
    expected = json.loads(reference_path.read_text())
    compiler = options.compiler.resolve()
    helper = folder / "native-string-asan.o"
    if options.asan:
        checked(["cc", "-O1", "-g", "-fPIC", "-fsanitize=address,undefined", "-c",
                 Path(__file__).parents[1] / "src/backend/string_support.c", "-o", helper])
    env = dict(os.environ, ASAN_OPTIONS="abort_on_error=1:detect_leaks=1", UBSAN_OPTIONS="halt_on_error=1")
    observations = []
    for opt in ("-O0", "-O2"):
        for name, (_, data) in CASES.items():
            source, exe = folder / f"{name}.py", folder / f"{name}{opt}"
            checked([compiler, "build", source, opt, "-o", exe])
            for index, item in enumerate(data):
                result = run([exe], item)
                assert (result.returncode, result.stdout.hex(), result.stderr) == (0, expected[name][index], b""), (name, opt, result)
            if options.asan:
                safe = instrument(folder, exe, helper)
                for index, item in enumerate(data):
                    result = run([safe], item, env)
                    assert (result.returncode, result.stdout.hex(), result.stderr) == (0, expected[name][index], b""), (name, opt, result)
            observations.append({"case": name, "mode": opt, "inputs": len(data)})
        for name, (body, data, stdout, error) in ERRORS.items():
            source, exe = folder / f"{name}.py", folder / f"{name}{opt}"
            source.write_text(body, encoding="utf-8")
            checked([compiler, "build", source, opt, "-o", exe])
            runnables = [exe]
            if options.asan:
                runnables.append(instrument(folder, exe, helper))
            for app in runnables:
                result = run([app], data, env)
                assert (result.returncode, result.stdout) == (1, stdout) and result.stderr.endswith(f": {error}\n".encode()), (name, opt, result)
            observations.append({"case": name, "mode": opt, "error": error})
    for name, (text, diagnostic) in BAD.items():
        source = folder / f"{name}.py"
        source.write_text(text + "\n", encoding="utf-8")
        result = run([compiler, "check", source])
        assert result.returncode == 1 and diagnostic.encode() in result.stderr, (name, result)
        observations.append({"case": name, "diagnostic": diagnostic})
    wrapper = folder / "allocator.c"
    wrapper.write_text(WRAPPER)
    source, exe = folder / "allocation.py", folder / "allocation"
    source.write_text(OWNED, encoding="utf-8")
    checked([compiler, "build", source, "-O0", "-o", exe])
    compact = folder / "compact-return-O0"
    for app, outcomes in ((exe, [(0, 2, "100\nxαβ\n"), (1, 0, ""), (2, 1, "100\n")]),
                          (compact, [(0, 2, "a\n"), (1, 0, ""), (2, 1, "")])):
        measured = folder / f"{app.name}-measured"
        checked(["cc", "-no-pie", f"{app}.o", f"{app}.string.o", wrapper,
                 "-Wl,--wrap=malloc,--wrap=free", "-o", measured])
        runnables = [measured]
        if options.asan:
            runnables.append(instrument(folder, app, helper, wrapper))
        for runnable in runnables:
            for failure, alloc, stdout in outcomes:
                result = run([runnable], env=dict(env, PYR_TEST_FAIL_AT=str(failure)))
                assert (result.returncode, result.stdout.decode()) == (int(failure > 0), stdout), result
                assert re.search(fr"^memory \d+ {alloc} {alloc} 0 ", result.stderr.decode(), re.MULTILINE), result
                if failure:
                    assert b"MemoryError" in result.stderr, result
                    if app == compact:
                        source_lines = (folder / "compact-return.py").read_text().splitlines()
                        marker = 'value = s +' if failure == 1 else 'return value['
                        site = next(i for i, line in enumerate(source_lines, 1) if marker in line)
                        assert f".py:{site}:".encode() in result.stderr, result
    dyn = folder / "dynamic-indexed-O2"
    static = folder / "static-indexed-O0"
    assert "string.index.offsets" in Path(f"{static}.ll").read_text()
    assert "Indexed" in Path(f"{static}.mir").read_text()
    cursor = Path(f"{folder / 'sequential-cursor-O0'}.ll").read_text()
    assert "utf8.cursor.check" in cursor and "string.index.offsets" not in cursor
    assert "build_index: {" in Path(f"{dyn}.mir").read_text()
    assert "pyr_native_string_codepoint" in Path(f"{dyn}.ll").read_text()
    indexed_allocations = folder / "indexed-allocator"
    checked(["cc", "-no-pie", f"{dyn}.o", f"{dyn}.string.o", wrapper,
             "-Wl,--wrap=malloc,--wrap=free", "-o", indexed_allocations])
    for failure, attempts in ((0, 1), (1, 2)):
        result = run([indexed_allocations], b"100\n", dict(env, PYR_TEST_FAIL_AT=str(failure)))
        assert result.returncode == 0 and result.stdout.hex() == expected["dynamic-indexed"][1], result
        assert re.search(fr"^memory {attempts} 1 1 0 ", result.stderr.decode(), re.MULTILINE), result
    with open("/dev/full", "wb") as sink:
        failure = subprocess.run([folder / "unicode-O2"], stdout=sink, stderr=subprocess.PIPE, timeout=10)
        assert failure.returncode == 1 and b"NativeIOError" in failure.stderr, failure
    assert not Path(f"{folder / 'literal-length-only-O2'}.string.o").exists()
    assert "concat_window" in Path(f"{compact}.ll").read_text()
    checked(["cc", "-Wall", "-Wextra", "-Werror", Path(__file__).with_name("string_storage_probe.c"),
             f"{compact}.string.o", "-o", folder / "storage-probe"])
    checked([folder / "storage-probe"])
    (folder / "results.json").write_text(json.dumps(dict(cases=observations, asan=options.asan,
        allocation_failures=4, injected_output_failure=True), indent=2) + "\n")
    print(f"{len(observations)} string contracts passed, plus allocator and output failure checks")


if __name__ == "__main__":
    main()
