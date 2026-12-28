"""Check the frozen r12 compiler at remainder-width and first-error boundaries."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


COMPILER_SHA = "7ad42760f43fd8dd1fa15382e98519a1dadc4512d4705c4c45b8585766fbdf40"
I64_MIN, I64_MAX = -(1 << 63), (1 << 63) - 1
HEADER = """\
class Record:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

observed = int(input())
records: list[Record] = [Record(observed)]
x = records[0].value
"""
WIDTH = """\
if x >= 0:
    small = x % 4294967295
    print((small + 1) % 251)
    print((small + 2) % 251)
    product = (x % 1073741823) * 4
    print((product + 7) % 251)
    print((product + 8) % 251)
    print((small + 1) % 4294967295)
    print((small + 2) % 4294967297)
    print(x % 1)
    print(x % 4294967296)
"""
SIGNED = """\
print(x % 251)
print(x % -251)
print(x % -1)
print(x % 4294967295)
print(x % -4294967295)
"""
CHECKED_ADD = """\
print(17)
print((x + 1) % 251)
print(87 % (x - x))
print(999)
"""
CHECKED_MULTIPLY = """\
print(23)
print((x * 2) % 251)
print(87 % (x - x))
print(999)
"""
DIVISOR_FIRST = """\
print(31)
print(87 % (x - x))
print((x + 1) % 251)
print(999)
"""
CASES = {
    "unsigned_width": (WIDTH, (0, 1, 250, 251, 252, 1073741822, 1073741823,
                               4294967293, 4294967294, 4294967295, 4294967296, I64_MAX)),
    "signed_remainders": (SIGNED, (I64_MIN, -4294967296, -4294967295, -252, -251, -1, 0, 1, 4294967296, I64_MAX)),
    "checked_add": (CHECKED_ADD, (0, I64_MAX - 1, I64_MAX)),
    "checked_multiply": (CHECKED_MULTIPLY, (-(1 << 62) - 1, -(1 << 62), 0, (1 << 62) - 1, 1 << 62)),
    "divisor_first": (DIVISOR_FIRST, (0, I64_MAX)),
}


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def exactly(command, value=None):
    return subprocess.run(command, input=None if value is None else f"{value}\n",
                          text=True, capture_output=True)


def expected_error(name, value, source):
    if name == "checked_add" and value == I64_MAX:
        return source.splitlines().index("print((x + 1) % 251)") + 1, "NativeIntegerRange", "17\n"
    if name == "checked_multiply" and not I64_MIN <= value * 2 <= I64_MAX:
        return source.splitlines().index("print((x * 2) % 251)") + 1, "NativeIntegerRange", "23\n"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    assert sha(args.compiler) == COMPILER_SHA
    args.output.mkdir(parents=True, exist_ok=False)
    evidence = {"compiler_sha256": COMPILER_SHA, "python": sys.version, "cases": {}}
    for name, (body, inputs) in CASES.items():
        location = args.output / name
        location.mkdir()
        source = location / "source.py"
        original = HEADER + body
        source.write_text(original)
        apps = {f"O{level}": location / f"app-O{level}" for level in (0, 2)}
        builds = {}
        for level, app in apps.items():
            built = exactly([args.compiler, "build", source, f"-{level}", "-o", app])
            assert built.returncode == 0, built
            builds[level] = {"elf_sha256": sha(app), "ir_sha256": sha(app.with_suffix(".opt.ll"))}
        cases = []
        for value in inputs:
            checked = expected_error(name, value, original)
            oracle = exactly([sys.executable, source], value)
            if checked is None and oracle.returncode:
                assert "ZeroDivisionError:" in oracle.stderr
                checked = original.splitlines().index("print(87 % (x - x))") + 1, "ZeroDivisionError", oracle.stdout
            records = {}
            for level, app in apps.items():
                result = exactly([app], value)
                if checked is None:
                    assert (result.returncode, result.stdout, result.stderr) == (0, oracle.stdout, ""), result
                else:
                    line, kind, output = checked
                    assert result.returncode and result.stdout == output, (name, value, result, checked)
                    assert result.stderr.rstrip().endswith(f":{line}: {kind}"), (result, checked)
                records[level] = {"status": result.returncode, "stdout": result.stdout, "stderr": result.stderr}
            cases.append({"input": value, "oracle_stdout": oracle.stdout, "oracle_status": oracle.returncode,
                          "native_error": checked, "executions": records})
        evidence["cases"][name] = {"source_sha256": sha(source), "builds": builds, "inputs": cases}
    (args.output / "results.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(sum(2 * len(case["inputs"]) for case in evidence["cases"].values()), "r12 boundary executions passed")


if __name__ == "__main__":
    main()
