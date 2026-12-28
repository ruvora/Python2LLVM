"""Rebuild V166 approval artifacts and compare candidate ELFs byte for byte."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess

from benchmark import save
from regress_v164 import cases


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("approved", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    options.output.mkdir(parents=True, exist_ok=True)
    report = {"compiler_sha256": digest(options.compiler), "cases": {}}
    barriers = {f"{group}-{name}": previous.parent / "allocator-barrier.o"
                for group, name, _, previous, _, _, _, barrier in cases(options.approved.parent.parent)
                if barrier}
    suites = ("v165", "final-primary", "final-targets", "final-long", "independent-final")
    for suite in suites:
        baseline = options.approved / suite
        folder = options.output / suite
        folder.mkdir(exist_ok=True)
        records = json.loads((baseline / "results.json").read_text())
        if suite == "independent-final":
            records = {"cases": {"original": {"elf_sha256": records["original_elf_sha256"]}}}
        for case, entry in records["cases"].items():
            meta = json.loads((baseline / f"{case}.json").read_text())
            source = Path(meta["source"])
            previous = baseline / case
            expected = entry.get("candidate_sha256", entry.get("elf_sha256"))
            if digest(previous) != expected:
                raise ValueError(f"{suite}/{case} is inconsistent with approved measurements")
            elf = folder / case
            subprocess.run([options.compiler, "build", source, "-O2", "-o", elf], check=True,
                           stdout=subprocess.DEVNULL)
            if suite == "v165" and case in barriers:
                subprocess.run(["cc", "-no-pie", f"{elf}.o", barriers[case],
                                "-Wl,--wrap=malloc", "-o", elf], check=True)
            actual = digest(elf)
            ir_equal = (baseline / f"{case}.opt.ll").read_bytes() == (folder / f"{case}.opt.ll").read_bytes()
            report["cases"][f"{suite}/{case}"] = {
                "v166_elf_sha256": expected, "candidate_elf_sha256": actual,
                "elf_identical": actual == expected, "optimized_ir_identical": ir_equal,
            }
            save(options.output / "regression.json", report)
    print(f"Identical ELFs: {sum(case['elf_identical'] for case in report['cases'].values())} "
          f"/ {len(report['cases'])}")


if __name__ == "__main__":
    main()
