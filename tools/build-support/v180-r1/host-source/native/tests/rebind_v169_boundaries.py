"""Rebuild the approved r12 remainder fixtures with r15 and bind their evidence."""
import argparse
from pathlib import Path
import subprocess

from benchmark import save
from measure_v166_relative import read, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("prior", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    previous = read(args.prior / "results.json")
    args.output.mkdir(parents=True, exist_ok=False)
    receipt = {"compiler_sha256": sha(args.compiler), "r12_results_sha256": sha(args.prior / "results.json"), "cases": {}}
    for name, spec in previous["cases"].items():
        folder = args.output / name
        folder.mkdir()
        source = args.prior / name / "source.py"
        assert sha(source) == spec["source_sha256"]
        row = {}
        for level, build in spec["builds"].items():
            output = folder / f"app-{level}"
            subprocess.run([args.compiler, "build", source, f"-{level}", "-o", output], check=True)
            original = args.prior / name / output.name
            assert sha(original) == build["elf_sha256"]
            digest = sha(output)
            row[level] = {"candidate_sha256": digest, "r12_sha256": build["elf_sha256"],
                          "identical": digest == build["elf_sha256"], "reexecuted": 0}
            if not row[level]["identical"]:
                for case in spec["inputs"]:
                    run = subprocess.run([output], input=f"{case['input']}\n", text=True, capture_output=True)
                    assert {"status": run.returncode, "stdout": run.stdout, "stderr": run.stderr} == case["executions"][level]
                    row[level]["reexecuted"] += 1
        receipt["cases"][name] = row
    save(args.output / "results.json", receipt)
    print("exact ELF matches", sum(row["identical"] for case in receipt["cases"].values() for row in case.values()), flush=True)


if __name__ == "__main__":
    main()
