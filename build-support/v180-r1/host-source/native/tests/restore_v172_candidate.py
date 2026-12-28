"""Check restored compiler behavior on the V172 candidate workloads."""

import argparse
import json
from pathlib import Path
import subprocess

from measure_v166_relative import sha


def restore(compiler, bridge, build, output):
    manifest = json.loads((build / "built.json").read_bytes())
    report = {"approved_compiler_sha256": manifest["compiler_sha256"],
              "restored_compiler_sha256": sha(compiler), "restored_bridge_sha256": sha(bridge),
              "cases": {}}
    output.mkdir()
    for case, row in manifest["cases"].items():
        source = build / case / "source.py"
        approved = build / case / "native"
        assert sha(source) == row["source_sha256"] and sha(approved) == row["elfs"]["native"]
        folder = output / case
        folder.mkdir()
        app = folder / "native"
        subprocess.run([compiler, "build", source, "-O2", "-o", app], check=True, stdout=subprocess.DEVNULL)
        for count in (0, 137):
            args = {"input": f"{count}\n".encode(), "capture_output": True, "check": True, "timeout": 30}
            actual = subprocess.run([app], **args)
            assert not actual.stderr and actual.stdout.decode() == row["smoke"][str(count)], (case, count)
        report["cases"][case] = {"approved_sha256": row["elfs"]["native"],
                                 "restored_sha256": sha(app), "inputs": [0, 137]}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("bridge", type=Path)
    parser.add_argument("build", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    restore(args.compiler, args.bridge, args.build, args.output)
