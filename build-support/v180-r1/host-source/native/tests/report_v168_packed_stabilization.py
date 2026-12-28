"""Summarize the V168 candidate without discarding earlier samples."""

import argparse
from collections import Counter
from pathlib import Path
import re

from benchmark import save
from benchmark_reference_dicts import digest
from measure_v166_relative import read, rebuild_independent


def records(candidate, sha):
    data = {}
    for group in ("core", "new", "cross", "error", "long-cross-resolution"):
        evidence = candidate / group / "results.json"
        report = read(evidence)
        assert report["compiler_sha256"] == sha, evidence
        for name, row in report["cases"].items():
            data[name] = {
                "source": str(evidence), "elfs": row["elfs"],
                **{arm: {kind: row[arm][kind] for kind in ("cpu", "rss")}
                   for arm in ("indexmap", "matched")},
            }
    for group in ("new", "error"):
        evidence = candidate / "confirmation" / group / "pooled.json"
        for name, row in read(evidence).items():
            for arm, metric in row.items():
                assert metric["paired_samples"] == 30
                data[name][arm]["cpu"] = metric["cpu"]
                data[name][arm]["cpu_confirmation"] = str(evidence)
    assert len(data) == 13
    return data


def regressions(root, candidate, audit):
    original = read(root / "relative-ab/results.json")["cases"]
    final = {}
    for name, row in original.items():
        if name == "independent-final/long-lookups":
            output = candidate / "relative-independent"
            output.mkdir(exist_ok=True)
            rebuilt = rebuild_independent(
                root.parent.parent / "native-v166/final-stability/independent-final",
                candidate / "elf-audit/independent-final/original", output,
            )
            candidate_sha = digest(rebuilt)
        else:
            candidate_sha = audit[name]["v168_sha256"]
        assert row["baseline_sha256"] == row["candidate_sha256"] == candidate_sha, name
        final[name] = {kind: row[kind] for kind in ("cpu", "rss") if kind in row}
    for stage in ("relative-confirmation", "relative-calibration-confirmation"):
        evidence = root / stage / "results.json"
        for name, row in read(evidence)["cases"].items():
            assert name in final
            final[name]["cpu"] = row["cpu"]
            final[name]["cpu_source"] = str(evidence)
    assert len(final) == 90
    assert sum("cpu" in row for row in final.values()) == 86
    assert sum("rss" in row for row in final.values()) == 87
    return final


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stabilization", type=Path)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    candidate = root / "release-review"
    sha = digest(candidate / "pyrustc-native")
    bindings = read(candidate / "measurement-bindings.json")
    assert bindings["compiler_sha256"] == sha
    assert len(bindings["cases"]) == 15 and all(row["identical"] for row in bindings["cases"].values())
    audit = read(candidate / "elf-audit/results.json")
    assert len(audit) == 90 and all(row["elf_identical"] for row in audit.values())
    new = records(candidate, sha)
    previous = regressions(root, candidate, audit)
    suites = {
        **{f"{arm}_{kind}": Counter(row[arm][kind]["verdict"] for row in new.values())
           for arm in ("indexmap", "matched") for kind in ("cpu", "rss")},
        **{f"v167_{kind}": Counter(row[kind]["verdict"] for row in previous.values() if kind in row)
           for kind in ("cpu", "rss")},
    }
    contracts = read(candidate / "contracts/contracts.json")
    integrity = read(root / "final/protected-files.json")
    fastapi = read(root / "final/v159-fastapi/baseline-comparison.json")
    linux = (root / "final/linux-v159-offline.log").read_text()
    legacy_passes = [int(count) for count in re.findall(r"test result: ok\. (\d+) passed", linux)]
    assert contracts["compiler_sha256"] == sha
    assert integrity == {"count": 1330, "differences": {}}
    assert fastapi["cases"] == 8 and fastapi["responses_identical"] and fastapi["elf_identical"]
    assert len(legacy_passes) == 11 and sum(legacy_passes) == 234
    save(candidate / "release-evidence.json", {
        "compiler_sha256": sha,
        "official_baseline": "V167",
        "quantitative_release": all(count.get("PASS", 0) == sum(count.values()) for count in suites.values()),
        "suites": suites, "new": new, "v167_relative": previous,
        "approved_elfs_identical": len(audit), "measurement_artifacts_bound": len(bindings["cases"]),
        "cp_differential_and_sanitizer_executions": len(contracts["passed"]),
        "diagnostics": len(contracts["diagnostics"]), "compatibility": {
            "protected_files": integrity["count"], "fastapi_responses": fastapi["cases"],
            "linux_v159_passes": sum(legacy_passes),
        },
    })
    for label, stats in suites.items():
        print(label, dict(stats))


if __name__ == "__main__":
    main()
