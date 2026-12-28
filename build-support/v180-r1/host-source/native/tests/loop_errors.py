"""Check optimized counted loops and the ordering of first checked failures."""
import argparse
import json
from pathlib import Path
import subprocess


SOURCE = """\
initial = int(input())
stop = int(input())
for i in range(stop):
{observable}    initial += i + 1
print(initial)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    results = []
    maximum = (1 << 63) - 1
    for observe in (False, True):
        name = "print-before-check" if observe else "checked-reduction"
        source = folder / f"{name}.py"
        source.write_text(SOURCE.format(observable="    print(i)\n" if observe else ""))
        builds = [folder / f"{name}{mode}" for mode in ("-O0", "-O2")]
        for build, mode in zip(builds, ("-O0", "-O2")):
            subprocess.run([options.compiler.resolve(), "build", source, mode, "-o", build], check=True)
        for stop in (-2, 0, 1, 2, 7, 8, 9, 15, 16, 17, 32):
            n = max(stop, 0)
            wanted = ("".join(f"{i}\n" for i in range(n)) if observe else "") + f"{n * (n + 1) // 2}\n"
            check(builds, 0, stop, 0, wanted, "")
            results.append(dict(case=name, stop=stop, status=0))
        for fail in range(17):
            # Start far enough below MAX_I64 for exactly `fail` additions.
            initial = maximum - fail * (fail + 1) // 2
            wanted = "".join(f"{i}\n" for i in range(fail + 1)) if observe else ""
            line = 5 if observe else 4
            check(builds, initial, 32, 1, wanted, f"{source}:{line}: NativeIntegerRange\n")
            results.append(dict(case=name, failing_iteration=fail, status=1, line=line))
    (folder / "loop-errors.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"{len(results)} cases matched output and exact first-error behavior at O0 and O2")


def check(builds, initial, stop, status, stdout, stderr):
    for build in builds:
        result = subprocess.run([build], input=f"{initial}\n{stop}\n", capture_output=True, text=True, timeout=10)
        assert (result.returncode, result.stdout, result.stderr) == (status, stdout, stderr), (build, result)


if __name__ == "__main__":
    main()
