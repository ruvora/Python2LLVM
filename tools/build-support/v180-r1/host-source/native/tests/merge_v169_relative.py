"""Merge disjoint V169 regression measurements and verify sample bindings."""
import argparse
from pathlib import Path

from benchmark import save, summarize
from measure_v166_relative import read, sha


def check_initial(folder, name, spec, row):
    path = folder / name / "samples.json"
    assert sha(path) == row["samples_sha256"]
    samples = read(path)
    if "cpu" in row:
        n = str(spec["input"])
        net = [{arm: [group[arm][n]["cpu_ns"] - group[arm]["0"]["cpu_ns"]
                      for group in pair] for arm in ("baseline", "candidate")} for pair in samples["cpu"]]
        floor = min(sum(values) if spec["whole_group_floor"] else min(values) for pair in net for values in pair.values())
        assert floor == row["minimum_ns"] and len(net) == spec["pairs"]
        verdict = summarize([sum(pair["candidate"]) / sum(pair["baseline"]) for pair in net], 1.05, False)
        if floor < spec["floor"]:
            verdict["verdict"] = "MEASUREMENT_UNRESOLVED"
        assert row["cpu"] == verdict, name
    if "rss" in row:
        peaks = samples["rss"]
        assert len(peaks) == 15
        assert all(pair["baseline"]["output_sha256"] == pair["candidate"]["output_sha256"] for pair in peaks)
        assert row["rss"] == summarize([pair["candidate"]["peak_rss_kib"] / pair["baseline"]["peak_rss_kib"]
                                        for pair in peaks], 1.10, False), name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("dirs", type=Path, nargs="+")
    parser.add_argument("--resolution", type=Path, nargs="*", default=[])
    args = parser.parse_args()
    report = {"cases": {}, "expected": [], "resolutions": {}}
    expected = set()
    for folder in args.dirs:
        protocol_path = folder / "protocol.json"
        protocol, result = (read(protocol_path), read(folder / "results.json"))
        assert result["protocol_sha256"] == sha(protocol_path)
        expected.update(protocol["cases"])
        for name, row in result["cases"].items():
            assert name not in report["cases"], name
            spec = protocol["cases"][name]
            check_initial(folder, name, spec, row)
            report["cases"][name] = {**row, "source": str(folder / "results.json"),
                                     "approved_sha256": spec["elf"]["approved_sha256"],
                                     "candidate_sha256": spec["elf"]["candidate_sha256"]}
    for folder in args.resolution:
        protocol, result = read(folder / "protocol.json"), read(folder / "results.json")
        assert result["protocol_sha256"] == sha(folder / "protocol.json")
        for name, row in result["cases"].items():
            assert name in report["cases"] and name not in report["resolutions"]
            assert report["cases"][name]["cpu"]["verdict"] != "PASS"
            assert protocol["cases"][name]["elf"]["candidate_sha256"] == report["cases"][name]["candidate_sha256"]
            if row["aa"]["verdict"] == "PASS":
                assert sha(folder / name / "ab.json") == row["samples_sha256"]
            report["resolutions"][name] = {**row, "source": str(folder / "results.json")}
    report["expected"] = sorted(expected)
    report["pending"] = sorted(expected - set(report["cases"]))
    for name, row in report["cases"].items():
        if name in report["resolutions"]:
            row["initial_cpu"] = row["cpu"]
            row["cpu"] = report["resolutions"][name]["cpu"]
    report["counts"] = {metric: {verdict: sum(row.get(metric, {}).get("verdict") == verdict
                                             for row in report["cases"].values())
                                  for verdict in ("PASS", "PERFORMANCE_FAIL", "MEASUREMENT_UNRESOLVED")}
                        for metric in ("cpu", "rss")}
    save(args.output, report)
    print(len(report["cases"]), "of", len(expected), report["counts"], flush=True)


if __name__ == "__main__":
    main()
