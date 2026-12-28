"""Audit the completed specialization benchmark without altering raw samples."""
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
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/specialization-results.json")
    parser.add_argument("--snapshot", type=Path, default=ROOT / "target/benchmark-specialization/source-snapshot.json")
    parser.add_argument("--engine-snapshot", type=Path, default=ROOT / "target/benchmark-specialization/engine-snapshot.json")
    parser.add_argument("--tests-log", type=Path, default=ROOT / "target/specialization-workspace-tests.log")
    parser.add_argument("--expected-tests", type=int, required=True)
    args = parser.parse_args()
    harness = module("specialization_compare", ROOT / "scripts/compare-benchmarks.py")
    reporter = module("specialization_report", ROOT / "scripts/report-specialization.py")
    data = json.loads(read(args.input))
    reporter.validate(data)
    harness.validate_build(data["Build"])
    harness.validate_baseline(data["Baseline"], data["Build"])
    require(data["Baseline"]["CompilerSha256"] == "ED25CF183BDC66780E1DD46569BCF3C4E9A732F10D2C997A58FBCE628EA40972",
            "This round compares against the immediately preceding optimized compiler")
    require(data["HarnessSha256"] == digest(ROOT / "scripts/compare-benchmarks.py"), "Harness changed")
    snapshot = json.loads(read(args.snapshot))
    current = {p.relative_to(ROOT).as_posix() for folder in ("compiler/src", "runtime/src")
               for p in (ROOT / folder).rglob("*") if p.is_file()}
    current.update(("Cargo.toml", "compiler/Cargo.toml", "runtime/Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "runtime/build.rs"))
    require(current == {r["Path"] for r in snapshot}, "Source file set changed")
    for rec in snapshot:
        require(digest(ROOT / rec["Path"]) == rec["Sha256"], "Source changed: " + rec["Path"])
    fingerprint = hashlib.sha256("\n".join(f"{r['Path']} {r['Sha256']}" for r in snapshot).encode()).hexdigest().upper()
    previous = {e["Id"]: e for e in json.loads(read(args.engine_snapshot))}
    for engine in data["Engines"]:
        if not engine["Native"]:
            require(digest(engine["Executable"]) == engine["BinarySha256"] == previous[engine["Id"]]["BinarySha256"],
                    "Runtime executable changed: " + engine["Id"])
    log = read(args.tests_log)
    require(not re.search(r"test result: FAILED|error: test failed", log), "Failed regression suite")
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed;", log)
    require(summaries and all(failed == "0" for _, failed in summaries), "Missing or failed regression summaries")
    passed = sum(int(count) for count, _ in summaries)
    require(args.expected_tests > 457 and passed == args.expected_tests, "Unexpected final regression count")
    require({w["Name"]: w["Count"] for w in data["Workloads"]} == harness.COUNTS, "Benchmark input changed")
    data["CompletedAtUtc"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    data["Audit"] = dict(ProductionSourcesUnchangedDuringMeasurement=True,
        ProductionSourceFingerprint=fingerprint, ProductionSourceRecords=snapshot,
        SourceSnapshotSha256=digest(args.snapshot), BaselineAndBuiltBinariesVerified=True,
        RuntimeExecutablesUnchanged=True, HarnessUnchanged=True, WarmMemoryProcessesPerEngine=3,
        RegressionTestsPassed=passed, RegressionSuites=len(summaries), TestLogSha256=digest(args.tests_log),
        MsvcPackageSha256=digest(ROOT / "dist/integration-x86_64-pc-windows-msvc.zip"), AuditorSha256=digest(__file__))
    harness.save(args.input, data)
    print(f"Verified: ten workloads, 91 successes, nine explicit JIT exclusions, {passed} regression tests")
    print("Production source fingerprint:", fingerprint)


if __name__ == "__main__":
    main()
