"""Continue a frozen V170 relative campaign after an interrupted run."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import save
from confirm_v169_r12 import ENVIRONMENT, condition, phase
from verify_v170_ownership_review import read, sha, verify_relative_confirmation


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("original", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("candidate_audit", type=Path)
    args = parser.parse_args()
    original, output = args.original, args.output
    protocol_path = original / "protocol.json"
    protocol = read(protocol_path)
    prior = read(original / "results.json")
    assert protocol["runner_sha256"] == sha(Path(__file__).with_name("confirm_v170_relative.py"))
    verify_relative_confirmation(original, protocol, prior, prior["cases"])
    assert prior["cases"].keys() <= protocol["cases"].keys()
    pending = [name for name in protocol["cases"] if name not in prior["cases"]]
    assert pending, "the original campaign already finished"

    cpu = protocol["cpu"]
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.update(ENVIRONMENT)
    audit = read(args.candidate_audit)
    approved = {row["approved_sha256"] for group in ("older", "v169") for row in audit[group].values()
                if row["identical"] and row["candidate_sha256"] == row["approved_sha256"]}
    assert all(spec["elf"]["approved_sha256"] == spec["elf"]["candidate_sha256"]
               and spec["elf"]["approved_sha256"] in approved for spec in protocol["cases"].values())

    output.mkdir()
    shutil.copy2(protocol_path, output / "protocol.json")
    for name, row in prior["cases"].items():
        directory = output / name
        directory.mkdir(parents=True)
        for arm in ("aa", "ab"):
            if arm in row:
                target = shutil.copy2(original / name / f"{arm}.jsonl", directory)
                assert sha(Path(target)) == row[arm]["sha256"]
    summary = {"protocol_sha256": sha(protocol_path), "cases": dict(prior["cases"])}
    save(output / "results.json", summary)
    save(output / "continuation.json", {
        "original_protocol_sha256": sha(protocol_path),
        "original_results_sha256": sha(original / "results.json"),
        "continuation_runner_sha256": sha(Path(__file__)),
        "candidate_audit_sha256": sha(args.candidate_audit),
        "completed_before_interruption": list(prior["cases"]),
        "pending_at_restart": pending,
        "interrupted_case_samples_preserved_separately": True,
    })
    for name in pending:
        spec = protocol["cases"][name]
        directory = output / name
        directory.mkdir(parents=True)
        with tempfile.TemporaryDirectory(dir="/measure") as scratch:
            apps = {}
            for arm, digest in (("baseline", "approved_sha256"), ("candidate", "candidate_sha256")):
                binary = Path(scratch) / arm
                shutil.copy2(spec["elf"][arm], binary)
                assert sha(binary) == spec["elf"][digest]
                apps[arm] = binary
            aa = phase({arm: apps["baseline"] for arm in apps}, spec, protocol, directory / "aa.jsonl", "aa")
            row = {"aa": aa, "verdict": "MEASUREMENT_UNRESOLVED"}
            if aa["cpu"]["candidate"]["verdict"] == "PASS":
                ab = phase(apps, spec, protocol, directory / "ab.jsonl", "ab")
                row.update(ab=ab, verdict=ab["cpu"]["candidate"]["verdict"])
            summary["cases"][name] = row
            save(output / "results.json", summary)
            print(name, "A/A", aa["cpu"], "A/B", row.get("ab", {}).get("cpu"), flush=True)


if __name__ == "__main__":
    main()
