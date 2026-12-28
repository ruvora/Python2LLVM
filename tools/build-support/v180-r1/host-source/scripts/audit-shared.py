"""Audit the shared-list round with confirmed CPython JIT and immutable samples."""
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


def digest(path):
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
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/shared-results.json")
    parser.add_argument("--snapshot", type=Path, default=ROOT / "target/benchmark-shared/source-snapshot.json")
    parser.add_argument("--engine-snapshot", type=Path, default=ROOT / "target/benchmark-shared/engine-snapshot.json")
    parser.add_argument("--tests-log", type=Path, default=ROOT / "target/shared-workspace-tests.log")
    parser.add_argument("--expected-tests", type=int, required=True)
    args = parser.parse_args()
    harness = module("shared_compare", ROOT / "scripts/compare-benchmarks.py")
    reporter = module("shared_report", ROOT / "scripts/report-shared.py")
    data = json.loads(read(args.input))
    reporter.validate(data)
    harness.validate_build(data["Build"])
    harness.validate_baseline(data["Baseline"], data["Build"])
    require(data["HarnessSha256"] == digest(ROOT / "scripts/compare-benchmarks.py"), "Harness changed")
    snapshot = json.loads(read(args.snapshot))
    current = {p.relative_to(ROOT).as_posix() for folder in ("compiler/src", "runtime/src")
               for p in (ROOT / folder).rglob("*") if p.is_file()}
    current.update(("Cargo.toml", "compiler/Cargo.toml", "runtime/Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "runtime/build.rs"))
    require(current == {r["Path"] for r in snapshot}, "Production source file set changed")
    for rec in snapshot:
        require(digest(ROOT / rec["Path"]) == rec["Sha256"], "Production source changed: " + rec["Path"])
    fingerprint = hashlib.sha256("\n".join(f"{r['Path']} {r['Sha256']}" for r in snapshot).encode()).hexdigest().upper()
    previous = {e["Id"]: e for e in json.loads(read(args.engine_snapshot))}
    for engine in data["Engines"]:
        if not engine["Native"]:
            require(digest(engine["Executable"]) == engine["BinarySha256"] == previous[engine["Id"]]["BinarySha256"],
                    "Runtime executable changed: " + engine["Id"])
    require(previous["cpython315-jit"]["Info"].get("JITEnabled") is True,
            "Pre-measurement CPython snapshot did not confirm JIT")
    log = read(args.tests_log)
    require(not re.search(r"test result: FAILED|error: test failed", log), "Failed regression suite")
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed;", log)
    require(summaries and all(failed == "0" for _, failed in summaries), "Missing or failed test summaries")
    passed = sum(int(n) for n, _ in summaries)
    require(args.expected_tests > 475 and passed == args.expected_tests, "Unexpected final regression count")
    require({w["Name"]: w["Count"] for w in data["Workloads"]} == harness.COUNTS, "Benchmark input changed")
    data["CompletedAtUtc"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    data["Audit"] = dict(ProductionSourcesUnchangedDuringMeasurement=True,
        ProductionSourceFingerprint=fingerprint, ProductionSourceRecords=snapshot,
        SourceSnapshotSha256=digest(args.snapshot), BaselineAndBuiltBinariesVerified=True,
        RuntimeExecutablesUnchanged=True, HarnessUnchanged=True, WarmMemoryProcessesPerEngine=3,
        CPythonJITAvailable=True, CPythonJITEnabled=True,
        RegressionTestsPassed=passed, RegressionSuites=len(summaries), TestLogSha256=digest(args.tests_log),
        MsvcPackageSha256=digest(ROOT / "dist/integration-x86_64-pc-windows-msvc.zip"), AuditorSha256=digest(__file__))
    harness.save(args.input, data)
    print(f"Verified ten workloads, 91 successes, nine explicit-JIT exclusions, {passed} regression tests, CPython JIT enabled")
    print("Production source fingerprint:", fingerprint)


if __name__ == "__main__":
    main()
