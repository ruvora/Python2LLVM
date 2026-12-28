"""Compare native dictionary ELFs with CPython and exercise memory sanitizers."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

PROGRAMS = {
    "fixed": "d: dict[int, int] = {1: 100, 2: 200, 1: 300}\nalias = d\nalias[1] = 90\nprint(d[1])\nprint(d[2])\nprint(1 in d)\nprint(d is alias)\nprint(len(d))\n",
    "ordered": "def observe(x: int) -> int:\n    print(x)\n    return x\nd: dict[int, int] = {observe(1): observe(10), observe(2): observe(20), observe(1): observe(30)}\ndel d[1]\nd[1] = 99\nfor key in d:\n    print(key)\n    print(d[key])\n",
    "signed": "d: dict[int, int] = {}\nfor i in range(1000):\n    d[i * 16 - 8000] = i\nd[-9223372036854775808] = 21\nd[9223372036854775807] = 42\nprint(d[-9223372036854775808])\nprint(d[9223372036854775807])\nprint(-8001 not in d)\nprint(7984 in d)\n",
    "float": "d: dict[int, float] = {1: -0.0, 2: float(\"nan\")}\nd[3] = 1.25\nprint(d[1] == 0.0)\nprint(d[2] != d[2])\nfor key in d:\n    d[key] = d[key] + 0.5\nprint(d[3] == 1.75)\n",
    "update": "d: dict[int, int] = {1: 1, 2: 2, 3: 3}\nother: dict[int, int] = {}\nfor k in d:\n    d[k] = d[k] + 10\n    other[k] = d[k]\n    print(k)\nfor k in other:\n    print(other[k])\n",
    "rebind": "d: dict[int, int] = {1: 10, 2: 20}\nfor k in d:\n    d = {3: 30}\n    print(k)\nprint(d[3])\n",
    "borrow": "def fresh(n: int) -> dict[int, int]:\n    return {n: n, 0: 1}\ndef borrowed(d: dict[int, int]) -> dict[int, int]:\n    return d\nkeep = borrowed(fresh(44))\nalias = borrowed(keep)\nalias[5] = 17\nprint(keep is alias)\nprint(keep[44])\nprint(keep[5])\n",
    "overlap": "def fresh(x: int) -> dict[int, int]:\n    return {1: x}\nd = fresh(0)\nalias = d\nfor x in range(40):\n    alias = d\n    d = fresh(x)\nprint(alias[1])\nprint(d[1])\nprint(d is alias)\n",
    "same_arg": "def update(a: dict[int, int], b: dict[int, int]) -> int:\n    a[88] = 910\n    return b[88]\nd: dict[int, int] = {}\nprint(update(d, d))\n",
    "projection": "x = {\"a\": 10, \"b\": 20}\nprint(x[\"a\"])\n",
    "read_error": "def read(d: dict[int, int], key: int) -> int:\n    return d[key]\ndef outer(key: int) -> int:\n    return read({90: 12}, key)\nprint(7)\nprint(outer(-9223372036854775808))\n",
    "delete_error": "d: dict[int, float] = {}\ndel d[9223372036854775807]\n",
    "local_dict_ranges": "d: dict[int, int] = {}\nfor i in range(18):\n    d[i] = i\ns = 0\nfor k in d:\n    s = (s + d[k]) % 17\nprint(s)\n",
    "negative_dict_range": "d: dict[int, int] = {}\nfor i in range(4):\n    d[i] = -i\ns = 0\nfor k in d:\n    s = (s + d[k]) % 17\nprint(s)\n",
    "call_invalidation": "def update(d: dict[int, int]) -> None:\n    d[1] = -23\nd: dict[int, int] = {1: 2}\nupdate(d)\ns = 0\nfor k in d:\n    s = (s + d[k]) % 17\nprint(s)\n",
    "mixed_churn": "d: dict[int, int] = {}\nstate = 77\nfor step in range(20000):\n    state = (state * 1103515245 + 12345) % 2147483648\n    k = (state // 8192) % 151\n    if state % 4 == 0 and k in d:\n        del d[k]\n    else:\n        d[k] = step\norder = 0\nfor k in d:\n    order = (order * 7 + k * 2 + d[k]) % 10000019\nprint(len(d))\nprint(order)\n"
}
REJECTS = {
    "bool_key": "d = {1: 2}\nprint(d[True])\n",
    "float_key": "d = {1: 2}\nd[1.0] = 3\n",
    "mixed_values": "d = {1: 10, 2: 0.5}\n",
    "alias_deletion": "d = {1: 2, 3: 4}\nalias = d\nfor k in d:\n    del alias[k]\n",
    "call_insertion": "def update(d: dict[int, int]) -> None:\n    d[29] = 30\nd = {1: 2}\nfor k in d:\n    update(d)\n",
    "reassigned_key": "d = {1: 2}\nfor k in d:\n    k = 9\n    d[k] = 10\n"
}
ERRORS = {"read_error": (2, -9223372036854775808),
          "delete_error": (2, 9223372036854775807)}


def run(args):
    return subprocess.run(args, capture_output=True)


def checked(args):
    result = run(args)
    assert result.returncode == 0, (args, result.stdout, result.stderr)
    return result


def main(programs=PROGRAMS, rejects=REJECTS, errors=ERRORS, kinds=("dict",), *, compound_records=False):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--python", default="python3")
    parser.add_argument("--reference", type=Path)
    parser.add_argument("--asan", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[1]
    support = [args.output / f"sanitized-{kind}.o" for kind in kinds]
    packed_support = args.output / "sanitized-strpackeddict.o"
    if args.asan:
        os.environ["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
        os.environ["UBSAN_OPTIONS"] = "halt_on_error=1"
        for kind, obj in zip(kinds, support):
            extra = ["-DPYR_REFERENCE_LIST_STRINGS"] if kind == "string" and "ref_list" in kinds else []
            source = kind
            if kind == "strrefdict":
                extra = ["-DPYR_STRDICT_REFERENCE_VALUES"]
                source = "strdict"
            if kind == "record_dict":
                extra, source = ["-DPYR_DICT_RECORD_VALUES"], "dict"
                if compound_records:
                    extra.append("-DPYR_DICT_COMPOUND_VALUES")
            if kind == "strrecord_dict":
                extra, source = ["-DPYR_STRDICT_RECORD_VALUES"], "strdict"
            if kind == "ref_list" and "strrefdict" in kinds:
                extra = ["-DPYR_REF_ELEMENT_EXPORTS"]
            checked(["cc", "-O1", "-g", "-fsanitize=address,undefined", "-c",
                     *extra, root / f"src/backend/{source}_support.c", "-o", obj])
            if kind == "strrefdict":
                checked(["cc", "-O1", "-g", "-fsanitize=address,undefined", "-c", *extra,
                         "-DPYR_STRDICT_PACKED_VALUES", root / f"src/backend/{source}_support.c",
                         "-o", packed_support])
    reference_data = json.loads(args.reference.read_text()) if args.reference else reference(args.python, programs)
    evidence = {"compiler_sha256": hashlib.sha256(args.compiler.read_bytes()).hexdigest(),
                "python": reference_data["python"],
                "passed": [], "diagnostics": [], "sanitizer": args.asan}
    for name, source in programs.items():
        path = args.output / (name + ".py")
        path.write_text(source)
        expected = reference_data["programs"][name]
        for level in ("O0", "O2"):
            elf = args.output / f"{name}-{level}"
            checked([args.compiler, "build", path, "-" + level, "-o", elf])
            executables = [elf]
            if args.asan:
                tagged = elf.with_suffix(".asan.ll")
                original = Path(str(elf) + ".opt.ll").read_text()
                tagged.write_text(re.sub(r"^(define .*) \{$", r"\1 sanitize_address {", original,
                                         flags=re.MULTILINE))
                obj = elf.with_suffix(".asan.o")
                instrumented = elf.with_suffix(".asan")
                checked([shutil.which("opt-19") or "opt", "-passes=asan", "-S", tagged, "-o", tagged])
                checked([shutil.which("llc-19") or "llc", "-relocation-model=pic", "-filetype=obj", tagged, "-o", obj])
                metadata = json.loads(Path(str(elf) + ".json").read_text())
                objects = [packed_support if kind == "strrefdict"
                           and metadata.get("native_reference_dict_entry_stride") == 48 else runtime
                           for kind, runtime in zip(kinds, support)]
                checked(["cc", "-no-pie", "-fsanitize=address,undefined", obj, *objects, "-o", instrumented])
                executables.append(instrumented)
            for app in executables:
                actual = run([app.resolve()])
                assert [actual.returncode, actual.stdout.decode()] == expected, (name, app, expected, actual)
                if name in errors:
                    expected_error = errors[name]
                    if isinstance(expected_error, str):
                        assert actual.stderr.endswith(f":{expected_error}\n".encode()), actual.stderr
                    else:
                        line, key = expected_error
                        assert actual.stderr.endswith(f":{line}: KeyError: {key}\n".encode()), actual.stderr
                else:
                    assert actual.stderr == b"", actual.stderr
                evidence["passed"].append(app.name)
            if name == "fixed":
                for kind in ("dict", "strdict"):
                    assert not Path(str(elf) + f".{kind}.o").exists()
                    assert f"pyr_native_{kind}" not in Path(str(elf) + ".opt.ll").read_text()
    for name, source in rejects.items():
        path = args.output / (name + ".py")
        path.write_text(source)
        failure = run([args.compiler, "build", path, "-o", args.output / name])
        assert failure.returncode != 0 and failure.stderr, (name, failure)
        evidence["diagnostics"].append({"case": name, "stderr": failure.stderr.decode().strip()})
    (args.output / "contracts.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(f"{len(evidence['passed'])} executions, {len(evidence['diagnostics'])} diagnostics")


def reference(python, programs=PROGRAMS):
    results = {}
    for name, source in programs.items():
        result = run([python, "-c", source])
        results[name] = [result.returncode, result.stdout.decode()]
    return {"python": checked([python, "--version"]).stdout.decode().strip(), "programs": results}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        Path(sys.argv[2]).write_text(json.dumps(reference(sys.executable), indent=2) + "\n")
    else:
        main()
