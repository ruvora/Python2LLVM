"""Bind the V172 regression protocol to the approved V171 inputs and ELF audit."""

import argparse
import json
from pathlib import Path
from zipfile import ZipFile

from measure_v166_relative import read, save, sha


def freeze(archive, audit_path, output):
    receipt = read(archive / "RELEASE-BASELINE.json")
    assert (receipt["release"], receipt["candidate"]) == ("V171", "r8")
    review = archive / receipt["review_zip"]
    assert sha(review) == receipt["review_sha256"]
    with ZipFile(review) as saved:
        previous = json.loads(saved.read("relative/relative-inventory.json"))
        evidence = json.loads(saved.read("release-evidence.json"))
    audit = read(audit_path)
    assert audit["baseline_compiler_sha256"] == receipt["compiler_sha256"]
    assert evidence["counts"] == receipt["gates"]
    bindings = {row["approved_sha256"]: row for row in audit["cases"].values()}
    cases = {}
    for case, row in previous["cases"].items():
        original = row["elf"]["approved_sha256"]
        current = audit["cases"].get(case) or bindings[original]
        assert current["approved_sha256"] == original, case
        cases[case] = {**row, "elf": current}
    for name, item in receipt["new"].items():
        case = "v171/" + name
        current = audit["cases"][case]
        assert current["approved_sha256"] == item["elfs"]["native"]
        cases[case] = {"input": item["input"], "rss_input": item["input"], "groups": 1, "pairs": 15,
                       "floor": 20_000_000, "metric": ["cpu", "rss"], "whole_group_floor": True, "elf": current}
    assert {metric: sum(metric in row["metric"] for row in cases.values())
            for metric in ("cpu", "rss")} == {"cpu": 156, "rss": 157}
    output.mkdir(parents=True, exist_ok=False)
    save(output / "relative-inventory.json", {"audit_sha256": sha(audit_path),
         "approved_measurements_sha256": receipt["review_sha256"],
         "compiler_sha256": audit["compiler_sha256"], "cases": cases})
    probe = Path(__file__).resolve().parents[2] / "target/native-v160/stabilized-bench/peak-rss"
    save(output / "protocol.json", {"probe": str(probe), "probe_sha256": sha(probe),
         "baseline": receipt["compiler_sha256"], "compiler_sha256": audit["compiler_sha256"]})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("audit", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    freeze(args.archive, args.audit, args.output)
