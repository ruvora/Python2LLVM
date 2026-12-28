"""Measure independent delete/reinsert and row-update kernels from the churn case."""

import argparse
from pathlib import Path
from statistics import median
import subprocess
import sys
from textwrap import dedent, indent

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, run, save
from benchmark_reference_dicts import digest
from stabilize_reference_dicts import CASES


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    compilers = {"before": args.before.resolve(), "after": args.after.resolve()}
    count, _, text = CASES["delete-iterate-update"]
    full = dedent(text)
    insert_start = full.index('    if i % 3 == 0:')
    iteration_start = full.index('    v = "eight"')
    iteration_end = full.index("score = 0")
    kernels = {"delete-and-reinsert": full[:iteration_start] + full[iteration_end:],
               "read-and-replace-in-order": full[:insert_start] + full[iteration_start:],
               "combined": full}
    report = {"count": count, "pairs": 7, "cpu": cpu_pin(),
              "compilers": {label: digest(path) for label, path in compilers.items()}, "cases": {}}
    for name, body in kernels.items():
        source = output / f"{name}.py"
        source.write_text("def kernel(n: int) -> int:\n" + indent(body, "    ")
                          + "\nprint(kernel(int(input())))\n")
        elfs = {label: output / f"{name}-{label}" for label in compilers}
        for label, executable in elfs.items():
            subprocess.run([compilers[label], "build", source, "-O2", "-o", executable], check=True)
        samples = []
        for pair in range(report["pairs"]):
            order = tuple(elfs) if pair % 2 == 0 else tuple(reversed(elfs))
            inputs = (0, count) if pair % 2 == 0 else (count, 0)
            sample = {label: {n: run([elfs[label]], n) for n in inputs} for label in order}
            for n in inputs:
                assert all(sample[label][n]["status"] == 0 for label in order)
                assert sample["before"][n]["output"] == sample["after"][n]["output"]
            samples.append(sample)
        report["cases"][name] = {
            "samples": samples, "elfs": {label: digest(path) for label, path in elfs.items()},
            "cpu_ns_median": {label: median(sample[label][count]["cpu_ns"] - sample[label][0]["cpu_ns"]
                                           for sample in samples) for label in elfs},
        }
        save(output / "results.json", report)


if __name__ == "__main__":
    main()
