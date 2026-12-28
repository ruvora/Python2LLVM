"""Link the carried E06 relative CPU decision and preserve absolute B10 history."""

from argparse import ArgumentParser
from pathlib import Path

from harness import digest, dump, load


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("common", type=Path)
    args = parser.parse_args()
    current = load(args.common / "v110-r1-regression.json")
    assert current["runtime_environment_match"] and current["common_harness_match"]
    assert current["primary_elfs_equal"] == 197
    root = args.history / "target/native-v179"
    previous = root / "r1/final-review-evidence"
    approved = previous / "e06-relative-protocol.json"
    evidence = load(previous / "e06-relative-results.json")
    link = load(previous / "e06-relative-link.json")
    assert evidence["protocol_sha256"] == digest(approved)
    assert all(digest(previous / f"e06-relative-{arm}.json") == checksum
               for arm, checksum in evidence["samples"].items())
    raw = evidence["results"]["AB"]
    assert evidence["relative_verdict"] == raw["verdict"] == "PASS"
    assert raw["ci95"] == link["relative_cpu"]["approved_v177_ab_ci95"]
    assert load(approved)["rebuilt_sha256"] == digest(args.common / "v110-r1-e06-rebuilt")
    assert current["relative"]["v174/E06"]["cpu"] == "PRIOR_EXCEPTION_REVIEW"
    current["relative"]["v174/E06"]["cpu"] = "EQUIVALENT"
    for metric, count in (("cpu", 189), ("rss", 190)):
        rows = [value[metric] for value in current["relative"].values() if metric in value]
        assert rows == ["EQUIVALENT"] * count
    b10 = load(root / "a3/b10-01/results.json")
    record = load(previous / "b10-approval.json")
    assert record["scope"] == "V179-r1/B10/same_c_storage/absolute_cpu"
    assert not record["equivalent_eligible"] and record["verdict"] == b10["cpu"]["verdict"] == "PERFORMANCE_FAIL"
    dump(args.common / "summary.json", {"elf_matches": 197, "historical_cpu_equivalent": 189,
                                       "historical_rss_equivalent": 190, "e06_relative_cpu_ci95": raw["ci95"],
                                       "b10": b10["cpu"], "b10_exception_scope": record["scope"]})


if __name__ == "__main__":
    main()
