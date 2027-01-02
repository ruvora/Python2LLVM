"""Recover paired ratios from the original samples and verify reported intervals."""
from argparse import ArgumentParser
import gzip
import json
from pathlib import Path
import runpy

from catalogs import interval
from harness import digest, dump, load


HERE = Path(__file__).resolve().parents[2]
RUST = {
    "cpu": ("rust", "native", "cpu_per_request"),
    "rss": ("native", "rust", "peak_rss_kib"),
    "p95": ("native", "rust", "p95_ns"),
    "throughput": ("native", "rust", "peak_eligible_throughput"),
}
RELATIVE = {
    "cpu": ("native", "approved", "relative_cpu"),
    "rss": ("native", "approved", "peak_rss_kib"),
}
MIXED = {"cpu": ("candidate", "approved", "cpu_ns"), "rss": ("candidate", "approved", "peak_kib")}
POSTGRESQL = {
    "cpu": ("rust", "native", "app_cpu_ns"),
    "rss": ("native", "rust", "app_rss_kib"),
    "p95": ("native", "rust", "p95_ns"),
    "throughput": ("native", "rust", "throughput_rps"),
}


def read(path):
    return load(path) if path.is_file() else {}


def raw(path, expected):
    assert digest(path) == expected
    with gzip.open(path, "rt", encoding="utf-8") as stream:
        yield from map(json.loads, stream)


def ratios(pairs, metrics, decisions):
    result = {}
    for key, gate in decisions.items():
        if not gate.get("interval"):
            continue
        numerator, denominator, field = metrics[key]
        values = [pair[numerator][field] / pair[denominator][field] for pair in pairs]
        assert list(interval(values)) == gate["interval"], (key, interval(values), gate)
        result[key] = {"numerator": numerator, "denominator": denominator, "ratio_by_pair": values}
    return result


def score_arm(replay_score, spec, role, samples):
    def sample(_role, _condition, label):
        phase = label.removeprefix("review-")
        return (samples["cpu_resets"][int(phase.removeprefix("cpu-"))] if phase.startswith("cpu-")
                else samples["phases"][phase])
    return replay_score(spec, role, sample, "review")[1]


def loopback(root, plan):
    replay_score = runpy.run_path(str(HERE / "benchmarks/release-v120/qualify.py"))["score_arm"]
    formal = root / "scored"
    review = {}
    for name, spec in plan["pending"].items():
        folder = formal / name
        result = read(folder / "results.json")
        if "sample_sha256" not in result:
            continue
        if read(folder / "latency-eligibility.json").get("eligible") is False:
            spec = {**spec, "phases": {name: phase for name, phase in spec["phases"].items() if name != "latency"}}
        pairs = [{} for _ in spec["order"]]
        for row in raw(folder / "samples.jsonl.gz", result["sample_sha256"]):
            round_index, role = row["round"] - 1, row["arm"]
            assert 0 <= round_index < len(pairs) and role not in pairs[round_index]
            pairs[round_index][role] = score_arm(replay_score, spec, role, row["samples"])
        assert [list(pair) for pair in pairs] == spec["order"]
        review[name] = {"sample_sha256": result["sample_sha256"],
                        "rust": ratios(pairs, RUST, result["rust"]),
                        "relative_v130": ratios(pairs, RELATIVE, result.get("relative_v130", {}))}
    folder = formal / "mixed"
    result = read(folder / "results.json")
    if "sample_sha256" in result:
        pairs = list(raw(folder / "samples.jsonl.gz", result["sample_sha256"]))
        assert [list(pair) for pair in pairs] == plan["mixed"]["order"]
        review["mixed"] = {"sample_sha256": result["sample_sha256"],
                           "relative_v130": ratios(pairs, MIXED, result["relative_v130"])}
    return review


def external(root, folder):
    plan_path = folder / "plan.json"
    if not plan_path.is_file():
        return {}
    audit = load(root / "impact.json")
    assert digest(plan_path) == audit["external_plan_sha256"]
    plan = load(plan_path)
    script = Path("/history/scripts/v181/report-bench.py")
    assert digest(script) == plan["qualification"]["drivers"]["report-bench.py"]
    read_round = runpy.run_path(str(script))["read_round"]
    review = {}
    for name, result in read(folder / "results.json").items():
        if "rust" not in result:
            continue
        group = plan["v181"]["groups"][name]
        pairs = [{arm: read_round(folder / name, number, arm, plan["workloads"][name],
                                  name, group.get("shared_warmup", False))[0] for arm in order}
                 for number, order in enumerate(group["order"], 1)]
        assert len(pairs) == result["pairs"] == 32
        review[name] = {"rust": ratios(pairs, RUST, result["rust"])}
    return review


def collect(root, external_folder):
    plan_path = root / "plan.json"
    plan = load(plan_path)
    pg = read(root / "postgresql-score/results.json")
    postgres = {}
    if "sample_sha256" in pg:
        assert digest(root / "postgresql-score/samples.jsonl.gz") == pg["sample_sha256"]
        assert len(pg["pairs"]) == 30
        postgres = {"plan_sha256": pg["plan_sha256"], "sample_sha256": pg["sample_sha256"],
                    "rust": ratios(pg["pairs"], POSTGRESQL, pg["rust"])}
    return {"bootstrap": {"replicates": 20000, "seed": 1771501, "indices": [499, 19499]},
            "loopback_plan_sha256": digest(plan_path), "loopback": loopback(root, plan),
            "external": external(root, external_folder), "postgresql": postgres}


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for name in ("root", "external", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    dump(args.output, collect(args.root, args.external))
