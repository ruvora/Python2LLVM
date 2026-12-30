"""Compare the generated x86-64 mixed numeric operations with CPython."""

import argparse
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


OPERATORS = ("==", "!=", "<", "<=", ">", ">=")
CASES = (
    ("0", "0.0"),
    ("0", "-0.0"),
    ("0", "5e-324"),
    ("0", "-5e-324"),
    ("-1", "-1.5"),
    ("1", "1.5"),
    ("-2", "-1.5"),
    ("2", "1.5"),
    ("9007199254740993", "9007199254740992.0"),
    ("-9007199254740993", "-9007199254740992.0"),
    ("9007199254740992", "9007199254740992.0"),
    ("9223372036854775807", "9223372036854775808.0"),
    ("9223372036854774784", "9223372036854774784.0"),
    ("-9223372036854775808", "-9223372036854775808.0"),
    ("-9223372036854775808", "-9223372036854777856.0"),
    ("0", "1e309"),
    ("0", "-1e309"),
    ("0", "(1e309 - 1e309)"),
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="mixed-numeric-") as temporary:
        work = Path(temporary)
        source = work / "compare.py"
        program = ["def compare(i: int, f: float) -> None:"]
        for op in OPERATORS:
            program.extend((f"    print(i {op} f)", f"    print(f {op} i)"))
        program.extend(f"compare({integer}, {float_value})" for integer, float_value in CASES)
        source.write_text("\n".join(program) + "\n", encoding="utf-8")
        expected = subprocess.check_output([sys.executable, source], timeout=30)
        for level in ("-O0", "-O2"):
            binary = work / f"compare{level}"
            subprocess.run(
                [args.compiler.resolve(), "build", source, level, "-o", binary],
                check=True,
                timeout=60,
            )
            actual = subprocess.check_output([binary], timeout=30)
            if actual != expected:
                lines = zip(actual.splitlines(), expected.splitlines(), strict=True)
                for index, (got, want) in enumerate(lines):
                    if got != want:
                        integer, float_value = CASES[index // (2 * len(OPERATORS))]
                        operator = OPERATORS[index // 2 % len(OPERATORS)]
                        operands = (integer, float_value) if index % 2 == 0 else (float_value, integer)
                        raise AssertionError(
                            f"{level} {operands[0]} {operator} {operands[1]}: {got!r} != {want!r}"
                        )
        print(f"{len(CASES) * len(OPERATORS) * 2} comparisons matched CPython at each optimization level")


if __name__ == "__main__":
    main()
