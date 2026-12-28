"""Bind V168 CPU stabilization evidence to one compiler and the approved V167 ELFs."""

import argparse
from collections import Counter
from pathlib import Path
import re
import subprocess

from benchmark import save
from benchmark_reference_dicts import digest
from measure_v166_relative import read, rebuild_independent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("prior_evidence", type=Path)
    parser.add_argument("relative_recheck", type=Path)
    parser.add_argument("--insert-recalibration", type=Path)
    parser.add_argument("--rss-recheck", type=Path)
    parser.add_argument("--cache-comparison", type=Path)
    parser.add_argument("--retain-compaction-approval", type=Path,
                        help="Previously approved evidence to rebind using the exact compaction ELF")
    args = parser.parse_args()
    candidate = args.candidate.resolve()
    previous = read(args.prior_evidence)
    compiler_sha = digest(candidate / "pyrustc-native")
    bindings_path = candidate / "measurement-bindings.json"
    bindings = read(bindings_path)
    assert bindings["compiler_sha256"] == compiler_sha
    assert all(case["identical"] for case in bindings["cases"].values())

    rows = {}
    for group in ("core", "new", "cross", "error", "long-cross-resolution", "error-prebuilt"):
        source = candidate / group / "results.json"
        report = read(source)
        assert report["compiler_sha256"] == compiler_sha
        for name, row in report["cases"].items():
            binding = bindings["cases"][f"{group}/{name}"]
            assert binding["measured_elf_sha256"] == row["elfs"]["native"]
            rows[name] = {
                "source": str(source), "raw_sha256": digest(source), "elfs": row["elfs"],
                **{arm: {metric: row[arm][metric] for metric in ("cpu", "rss")}
                   for arm in ("indexmap", "matched")},
            }
    supplement = rows.pop("missing-payload-prebuilt")
    for group in ("core", "new", "cross", "error"):
        pooled = candidate / "confirmation" / group / "pooled.json"
        if not pooled.exists():
            continue
        for name, arms in read(pooled).items():
            for arm, result in arms.items():
                assert result["paired_samples"] == 30
                rows[name][arm]["cpu"] = result["cpu"]
                rows[name][arm]["cpu_confirmation"] = str(pooled)
    assert len(rows) == 13

    fresh_indexmap_cpu = dict(Counter(row["indexmap"]["cpu"]["verdict"] for row in rows.values()))
    if args.retain_compaction_approval:
        approved_path = args.retain_compaction_approval.resolve()
        approved = read(approved_path)["new"]["compaction"]
        assert approved["indexmap"]["cpu"]["verdict"] == "PASS"
        prior_group = Path(approved["source"]).parent
        prior_elf = prior_group / "compaction"
        prior_rust = prior_group / "control/target/release/v168-reference-control"
        current = rows["compaction"]["indexmap"]
        assert current["cpu"]["verdict"] == "MEASUREMENT_UNRESOLVED"
        old_hash = approved["elfs"]["native"]
        assert digest(prior_elf) == old_hash
        assert digest(prior_rust) == approved["elfs"]["indexmap"] == rows["compaction"]["elfs"]["indexmap"]
        rebuilt = candidate / "previous-elf-bindings/compaction"
        rebuilt.parent.mkdir(exist_ok=True)
        subprocess.run([candidate / "pyrustc-native", "build", f"{prior_elf}.py", "-O2", "-o", rebuilt],
                       check=True, stdout=subprocess.DEVNULL)
        assert digest(rebuilt) == old_hash
        current["fresh_cpu"] = current["cpu"]
        current["fresh_confirmation"] = current.pop("cpu_confirmation", None)
        current["cpu"] = approved["indexmap"]["cpu"]
        current["reused_approval"] = {
            "evidence": str(approved_path), "raw_results": approved["source"],
            "confirmation": approved["indexmap"].get("cpu_confirmation"),
            "prior_native_sha256": old_hash, "rebuilt_native_sha256": digest(rebuilt),
            "unchanged_indexmap_sha256": approved["elfs"]["indexmap"],
        }

    audit_path = candidate / "elf-audit/results.json"
    audit = read(audit_path)
    assert len(audit) == 90 and all(case["elf_identical"] for case in audit.values())
    relative = previous["v167_relative"]
    assert set(relative) - {"independent-final/long-lookups"} == set(audit) - {"independent-final/original"}
    previous_root = args.prior_evidence.resolve().parent.parent
    previous_ab = read(previous_root / "relative-ab/results.json")["cases"]
    independent_out = candidate / "relative-independent"
    independent_out.mkdir(exist_ok=True)
    independent = rebuild_independent(
        previous_root.parent.parent / "native-v166/final-stability/independent-final",
        candidate / "elf-audit/independent-final/original", independent_out,
    )
    for name, earlier in previous_ab.items():
        sha = digest(independent) if name == "independent-final/long-lookups" else audit[name]["v168_sha256"]
        assert earlier["baseline_sha256"] == earlier["candidate_sha256"] == sha, name
    for folder in (args.relative_recheck, args.insert_recalibration):
        if folder is None:
            continue
        recheck_path = folder.resolve() / "results.json"
        protocol_path = folder / "protocol.json"
        recheck = read(recheck_path)
        protocol = read(protocol_path)
        assert recheck["protocol_sha256"] == digest(protocol_path)
        for name, result in recheck["cases"].items():
            elf_sha = protocol["steps"][name]["elf_sha256"]
            assert audit[name]["v167_sha256"] == audit[name]["v168_sha256"] == elf_sha
            relative[name]["recheck_source"] = str(recheck_path)
            relative[name]["aa"] = result["aa"]["cpu"]
            if relative[name]["aa"]["verdict"] == "PASS":
                relative[name]["cpu"] = result["ab"]["cpu"]
                relative[name]["cpu_source"] = str(recheck_path)

    if args.rss_recheck:
        rss = read(args.rss_recheck)["cases"]
        assert set(rss) == {name for name, row in relative.items() if "rss" in row}
        for name, result in rss.items():
            elf_sha = digest(independent) if name == "independent-final/long-lookups" else audit[name]["v168_sha256"]
            assert result["baseline_sha256"] == result["candidate_sha256"] == elf_sha
            relative[name]["rss"] = result["rss"]
            relative[name]["rss_source"] = str(args.rss_recheck.resolve())

    suites = {f"{arm}_{metric}": dict(Counter(row[arm][metric]["verdict"] for row in rows.values()))
              for arm in ("indexmap", "matched") for metric in ("cpu", "rss")}
    for metric, expected in (("cpu", 86), ("rss", 87)):
        cases = [row[metric]["verdict"] for row in relative.values() if metric in row]
        assert len(cases) == expected
        suites[f"v167_{metric}"] = dict(Counter(cases))

    contracts = read(candidate / "contracts/contracts.json")
    assert contracts["compiler_sha256"] == compiler_sha and contracts["sanitizer"]
    unit_log = (candidate / "unit.log").read_text()
    storage_log = (candidate / "storage.log").read_text()
    v159_log = (candidate / "linux-v159.log").read_text()
    fastapi = read(candidate / "v159-fastapi/result.json")
    fastapi_comparison = read(candidate / "v159-fastapi/baseline-comparison.json")
    protected = read(candidate / "protected-files.json")
    linkage = (candidate / "linkage/build.execve").read_text()
    compatibility = {
        "linux_v159_passes": sum(map(int, re.findall(r"test result: ok\. (\d+) passed", v159_log))),
        "fastapi_responses": len(fastapi["RequestObservations"]),
        "fastapi_responses_and_elf_identical": fastapi_comparison["Tcp"] and fastapi_comparison["ELF"],
        "protected_files": protected["checks"], "protected_file_mismatches": len(protected["mismatches"]),
        "app_build_rust_invocations": len(re.findall(r'execve\("[^"\n]*/(?:cargo|rustc)"', linkage)),
    }
    assert compatibility == {"linux_v159_passes": 234, "fastapi_responses": 8,
                             "fastapi_responses_and_elf_identical": True, "protected_files": 1330,
                             "protected_file_mismatches": 0, "app_build_rust_invocations": 0}
    safety = {"unit_and_mir_passes": int(re.search(r"test result: ok\. (\d+) passed", unit_log)[1]),
              "differential_and_sanitizer_executions": len(contracts["passed"]),
              "diagnostics": len(contracts["diagnostics"]),
              "storage_sanitizer_configurations": storage_log.count("ownership, ordering, and cleanup passed")}
    assert safety["storage_sanitizer_configurations"] == 3

    cache_comparison = args.cache_comparison or candidate.parent / "review/hash-cache-comparison/results.json"
    evidence = {"compiler_sha256": compiler_sha, "official_baseline": "V167",
                "quantitative_release": "HOLD" if any(set(suite) != {"PASS"} for suite in suites.values())
                else "READY_FOR_REVIEW", "suites": suites, "new": rows,
                "fresh_indexmap_cpu": fresh_indexmap_cpu,
                "supplementary_prebuilt_missing": supplement, "v167_relative": relative,
                "approved_elfs_identical": len(audit), "elf_audit": str(audit_path),
                "measurement_bindings": str(bindings_path), "previous_evidence": str(args.prior_evidence),
                "safety": safety, "compatibility": compatibility,
                "storage_counters": str(candidate / "counters/results.json"),
                "cpu_stages": str(candidate / "stages"),
                "hash_cache_comparison": str(cache_comparison.resolve())}
    save(candidate / "release-evidence.json", evidence)
    print(suites)


if __name__ == "__main__":
    main()
