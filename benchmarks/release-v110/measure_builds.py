"""Measure public CLI build time and executable size against the v1.0.0 caps."""

from argparse import ArgumentParser
from pathlib import Path
from statistics import median
import subprocess
from time import perf_counter

from harness import digest, dump


def measure(cli, project, output):
    started = perf_counter()
    subprocess.run([cli, "build", "--project", project / "pyrustc.toml", "-o", output], check=True)
    return perf_counter() - started


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--installation", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir()
    native = args.installation / "native-prefix/bin/pyrustc"
    hybrid = args.installation / "hybrid-prefix/bin/pyrustc"
    builds = (
        ("a7a", native, args.stage / "apps/a7a", 5, 8),
        ("a7b", native, args.stage / "apps/a7b", 5, 8),
        ("filetype", hybrid, args.stage / "v180/pyrustc-v180/projects/filetype", 120, 48),
    )
    results = {}
    for name, cli, project, time_limit, size_limit in builds:
        first, repeat, sizes = [], [], []
        for index in range(3):
            output = args.out / f"{name}-{index}.elf"
            first.append(measure(cli, project, output))
            reference = digest(output)
            repeat.append(measure(cli, project, output))
            assert digest(output) == reference == digest(args.installation / "deployment" / f"{name}.elf")
            sizes.append(output.stat().st_size)
        results[name] = {"first_seconds": first, "repeat_seconds": repeat, "elf_bytes": sizes,
                         "first_median": median(first), "repeat_median": median(repeat),
                         "time_limit_s": time_limit, "size_limit_mib": size_limit,
                         "pass": max(median(first), median(repeat)) <= time_limit
                                 and max(sizes) <= size_limit * 1024**2}
        dump(args.out / "builds.json", results)
    assert all(row["pass"] for row in results.values()), results


if __name__ == "__main__":
    main()
