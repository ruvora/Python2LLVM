"""Verify final paired evidence and attach hashes without changing measurements."""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return Path(path).read_text(encoding="utf-8-sig")


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest().upper()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/optimized-results.json")
    parser.add_argument("--snapshot", type=Path, default=ROOT / "target/benchmark-optimization/final-source-snapshot.json")
    parser.add_argument("--tests-log", type=Path, default=ROOT / "target/optimization-final-range-tests.log")
    args = parser.parse_args()
    harness = module("comparison_audit", ROOT / "scripts/compare-benchmarks.py")
    reporter = module("optimization_audit_report", ROOT / "scripts/report-optimization.py")
    data = json.loads(read(args.input))
    reporter.validate(data)
    harness.validate_build(data["Build"])
    harness.validate_baseline(data["Baseline"], data["Build"])
    require(data["HarnessSha256"] == sha(ROOT / "scripts/compare-benchmarks.py"), "Harness changed")
    snapshot = json.loads(read(args.snapshot))
    recorded = {entry["Path"] for entry in snapshot}
    current = {p.relative_to(ROOT).as_posix() for folder in ("compiler/src", "runtime/src")
               for p in (ROOT / folder).rglob("*") if p.is_file()}
    current.update(("Cargo.toml", "compiler/Cargo.toml", "runtime/Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "runtime/build.rs"))
    require(current == recorded, "Production source file set changed")
    for entry in snapshot:
        require(sha(ROOT / entry["Path"]) == entry["Sha256"], "Source changed: " + entry["Path"])
    fingerprint = hashlib.sha256("\n".join(f"{e['Path']} {e['Sha256']}" for e in snapshot).encode()).hexdigest().upper()
    earlier = {e["Id"]: e for e in json.loads(read(ROOT / "target/benchmark-optimization/engine-snapshot.json"))}
    for engine in data["Engines"]:
        if engine["Native"]:
            continue
        require(sha(engine["Executable"]) == engine["BinarySha256"] == earlier[engine["Id"]]["BinarySha256"],
                "Interpreter changed: " + engine["Id"])
    log = read(args.tests_log)
    require(not re.search(r"test result: FAILED|error: test failed", log), "Failed regression suite")
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed;", log)
    require(summaries and all(failed == "0" for _, failed in summaries), "Missing or failed test summaries")
    require(sum(int(passed) for passed, _ in summaries) == 457, "Unexpected regression count")
    require({w["Name"]: w["Count"] for w in data["Workloads"]} == harness.COUNTS, "Workload inputs changed")
    data["CompletedAtUtc"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    data["Audit"] = dict(ProductionSourcesUnchangedDuringMeasurement=True,
        ProductionSourceFingerprint=fingerprint, ProductionSourceRecords=snapshot,
        SourceSnapshotSha256=sha(args.snapshot), BaselineAndBuiltBinariesVerified=True,
        RuntimeExecutablesUnchanged=True, HarnessUnchanged=True,
        RegressionTestsPassed=457, RegressionSuites=len(summaries), TestLogSha256=sha(args.tests_log),
        MsvcPackageSha256=sha(ROOT / "dist/integration-x86_64-pc-windows-msvc.zip"),
        AuditorSha256=sha(__file__))
    harness.save(args.input, data)
    print("Verified: 10 workloads, 91 successful combinations, 9 explicit JIT exclusions, 457 regression tests")
    print("Production source fingerprint:", fingerprint)


if __name__ == "__main__":
    main()
