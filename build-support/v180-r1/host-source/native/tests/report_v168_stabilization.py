"""Collect V168 stability evidence without converting pending gates to passes."""

import argparse
from collections import Counter
from pathlib import Path
import re

from benchmark import save
from benchmark_reference_dicts import digest
from measure_v166_relative import read


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stabilization", type=Path)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    refined = root / "refined"
    linked = read(refined / "measurement-bindings.json")
    compiler_sha = digest(refined / "pyrustc-native")
    semantics = read(refined / "contracts-plus/contracts.json")
    assert linked["compiler_sha256"] == semantics["compiler_sha256"] == compiler_sha

    confirmation = read(refined / "confirm/results.json")
    assert confirmation["compiler_sha256"] == compiler_sha
    new = {}
    for name, binding in linked["new"].items():
        path = Path(binding["original_results"])
        case = read(path)["cases"][name]
        if name in confirmation["cases"]:
            path = refined / "confirm/results.json"
            case = confirmation["cases"][name]
        else:
            assert binding["identical"], name
        new[name] = {"measurement": str(path), "measured_elfs": case["elfs"],
                     **{arm: case[arm] for arm in ("indexmap", "matched")}}

    cross_path = refined / "cross-aligned/results.json"
    cross = read(cross_path)
    assert cross["compiler_sha256"] == compiler_sha
    case = cross["cases"]["cross-view"]
    assert {arm: digest(Path(app[0])) for arm, app in case["apps"].items()} == case["elfs"]
    new["cross-view"] = {
        "measurement": str(cross_path),
        "measured_elfs": case["elfs"],
        **{arm: case[arm] for arm in ("indexmap", "matched")},
    }

    audit = read(refined / "elf-audit/results.json")
    previous_audit = read(root / "elf-audit/results.json")
    assert len(audit) == 90 and all(row["elf_identical"] for row in audit.values())
    assert audit == previous_audit
    relative = read(root / "relative-ab/results.json")
    for name, row in relative["cases"].items():
        if name != "independent-final/long-lookups":
            assert row["candidate_sha256"] == audit[name]["v168_sha256"], name
        else:
            # The native wrapper was rebuilt separately using the exact
            # kernel and support bytes identified by the original ELF audit.
            assert row["baseline_sha256"] == row["candidate_sha256"], name
    confirmation_path = root / "relative-confirmation/results.json"
    relative_confirmed = read(confirmation_path)["cases"] if confirmation_path.exists() else {}
    for name, row in relative_confirmed.items():
        assert relative["cases"][name]["cpu"]["verdict"] == "MEASUREMENT_UNRESOLVED"
        relative["cases"][name]["cpu"] = row["cpu"]
    pairs = {metric: Counter(row[metric]["verdict"] for row in relative["cases"].values() if metric in row)
             for metric in ("cpu", "rss")}
    new_gates = {arm: {metric: Counter(case[arm][metric]["verdict"] for case in new.values())
                      for metric in ("cpu", "rss")} for arm in ("indexmap", "matched")}
    system_tests = (root / "linux-v159.log").read_text(encoding="utf-8-sig")
    legacy = sum(map(int, re.findall(r"test result: ok\. (\d+) passed", system_tests)))
    fastapi = read(root / "v159-fastapi/result.json")
    old_fastapi = read(Path("target/native-v167/stabilization/final/v159-fastapi/result.json"))
    assert fastapi["RequestObservations"] == old_fastapi["RequestObservations"]
    integrity = read(root / "protected-files.json")
    assert integrity["count"] == 1330 and not integrity["differences"]

    result = {"compiler_sha256": compiler_sha, "status": "release-held",
              "relative_expected": {"cpu": 86, "rss": 87},
              "relative": {"elfs": len(relative["cases"]), "metrics": pairs,
                           "raw": str(root / "relative-ab/results.json"),
                           "confirmed": len(relative_confirmed)},
              "new": {"metrics": new_gates, "cases": new},
              "evidence": {"identical_approved_elfs": len(audit),
                           "differential_and_sanitized_runs": len(semantics["passed"]),
                           "diagnostics": len(semantics["diagnostics"]),
                           "linux_legacy_tests": legacy,
                           "fastapi_tcp_responses": len(fastapi["RequestObservations"]),
                           "protected_files": integrity["count"]}}
    save(root / "stabilization-evidence.json", result)
    print(result["relative"], new_gates, result["evidence"])


if __name__ == "__main__":
    main()
