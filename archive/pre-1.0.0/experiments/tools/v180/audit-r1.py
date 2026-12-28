"""Recalculate V180-r1 measurements and link the inherited regression evidence."""

from argparse import ArgumentParser
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import runpy
from statistics import median


HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parent
V179 = ROOT / "target/native-v179/r1"
AUDIT = runpy.run_path(str(HERE / "report-v179-app-gates.py"))
RUN, Q, load = (AUDIT[name] for name in ("RUNNER", "Q", "load"))
digest = Q["sha"]


def audit_app(path, fixtures, frozen, lock_path, lock, release):
    protocol, result = (load(path / name) for name in ("protocol.json", "results.json"))
    gate = path.name
    spec = lock["workloads"][gate]
    schedule = [["native", "rust"] if order == "native_first" else ["rust", "native"]
                for order in lock["timing"]["order"]]
    conditions = {name: list(value) for name, value in RUN["conditions"](spec).items()}
    assert result["gate"] == protocol["gate"] == gate
    assert protocol["lock"] == digest(lock_path) and protocol["cpus"] == lock["timing"]["cpus"]
    assert protocol["schedule"] == schedule and len(schedule) == lock["timing"]["pairs"]
    assert protocol["conditions"] == conditions
    state = spec.get("state")
    app = "a7b" if state else "a7a"
    if state:
        fixture = fixtures / f"stock-{state['initial_stock']}"
        manifest = ROOT / state["fixture"] / "build.json"
        assert digest(manifest) == state["metadata"]
        assert all(digest(fixture / "stock_reservation" / name) == expected
                   for name, expected in load(manifest)["sources"].items())
        native = fixture / "native"
    else:
        native = frozen / app
    assert protocol["native"] == digest(native)
    if gate == "APP08":
        control = load(V179 / "frozen/evidence/app08-fixture.json")["matched_rust"]
        assert control == digest(V179.parent / "a3/s04-host-01/matched-hold/a7a")
    else:
        control = release["elf"]["rust"][app]
        assert control == digest(V179.parent / "a1/controls-v3" / app)
    assert protocol["rust"] == control
    confirm_cpu = gate == "APP06"
    assert protocol["cpu_resets_per_arm"] == (2 if confirm_cpu else 1)
    samples = sha256()
    pairs = []
    with (path / "samples.jsonl").open("rb") as stream:
        for round_number, order in enumerate(schedule, 1):
            pair = {}
            for arm in order:
                raw = next(stream)
                samples.update(raw)
                row = json.loads(raw)
                assert (row["round"], row["arm"]) == (round_number, arm)
                phases = row["phases"]
                extra = phases.pop("cpu_reset") if confirm_cpu else None
                AUDIT["confirm_arm"](phases, protocol, arm)
                score = RUN["score"](phases, spec)
                if extra is not None:
                    AUDIT["confirm_arm"]({"cpu_rss": extra}, {**protocol, "conditions": {
                        "cpu_rss": conditions["cpu_rss"]}}, arm)
                    first = phases["cpu_rss"]
                    requests = first["requests"] + extra["requests"]
                    cpu = first["cpu_ns"] + extra["cpu_ns"]
                    score["cpu_per_request"] = cpu / requests
                    score["cpu_ok"] = (cpu >= spec["cpu_rss"]["minimum_process_cpu_ns"]
                                       and requests == first["valid"] + extra["valid"])
                assert score == row["score"]
                pair[arm] = score
            pairs.append(pair)
        assert not stream.read(1), gate
    assert samples.hexdigest() == result["samples"] and pairs == result["paired"]
    assert RUN["verdicts"](pairs, lock["limits"]) == result["gates"]
    gates = result["gates"]
    print(gate, " | ".join(f"{name} {value['interval'][0]:.2%}–{value['interval'][1]:.2%} {value['verdict']}"
                            for name, value in gates.items()), flush=True)
    return gates


def audit_relative(path, frozen, lock):
    protocol, result = (load(path / name) for name in ("protocol.json", "results.json"))
    previous = V179 / "relative-service-01/protocol.json"
    assert protocol["source_protocol"] == digest(previous)
    approved = load(previous)
    assert all(protocol[key] == approved[key] for key in ("order", "corpus", "requests", "minimum_cpu_ns", "cpus"))
    assert protocol["elf"] == {"approved": digest(V179 / "frozen/a7a/app"), "candidate": digest(frozen / "a7a")}
    path_raw = path / "samples.jsonl"
    assert result["samples"] == digest(path_raw)
    pairs = [json.loads(row) for row in path_raw.read_bytes().splitlines()]
    assert len(pairs) == len(protocol["order"]) == 30
    for pair, order in zip(pairs, protocol["order"]):
        assert list(pair) == order
        assert all(len(row["latency_ns"]) == protocol["requests"] for row in pair.values())
    stats = RUN["STATS"]
    for metric, key, limit_name in (("cpu", "cpu_ns", "relative_cpu_ratio_upper"),
                                    ("rss", "peak_kib", "relative_rss_ratio_upper")):
        limit = lock["limits"][limit_name]
        if metric == "cpu":
            assert all(row[key] >= protocol["minimum_cpu_ns"] for pair in pairs for row in pair.values())
        interval = stats["upper_interval"]([row["candidate"][key] / row["approved"][key] for row in pairs])
        assert result["gates"][metric] == {"limit": limit, "interval": interval,
                                           "verdict": stats["decision"](interval, limit)}
    return result["gates"]


def audit_builds(builds, frozen, native, hybrid):
    results = load(builds / "results.json")
    limits = (("A7-A", "fastapi_reference", "a7a", 5, 8), ("A7-B", "stock_reservation", "a7b", 5, 8),
              ("filetype", "filetype", "filetype", 120, 48))
    for label, project, app, seconds, mib in limits:
        row = results["builds"][label]
        assert len(row["cold"]) == len(row["repeat"]) == len(row["elf_bytes"]) == 3
        assert row["cold_median"] == median(row["cold"]) and row["repeat_median"] == median(row["repeat"])
        assert row["time_limit_s"] == seconds and row["size_limit_bytes"] == mib * 1048576
        for index, size in enumerate(row["elf_bytes"], 1):
            elf = builds / f"{project}-{index}"
            assert size == elf.stat().st_size and digest(elf) == digest(frozen / app)
        assert row["pass"] and max(row["cold_median"], row["repeat_median"]) <= seconds
        assert max(row["elf_bytes"]) <= row["size_limit_bytes"]
    for label, folder, cap in (("native", native, 224 * 1048576), ("hybrid", hybrid, 2 * 1024**3)):
        size = sum(path.stat().st_size for path in (folder / "payload").rglob("*") if path.is_file())
        assert results["packages"][label] == {"bytes": size, "limit": cap, "pass": size <= cap}
    return results


def audit_common(common, compiler):
    previous = V179 / "rebuild-regression-02"
    fresh = load(common / "v180-r1-regression.json")
    inherited = load(previous / "v179-r1-regression.json")
    assert fresh == inherited and fresh["compiler_sha256"] == digest(compiler)
    assert fresh["runtime_environment_match"] and fresh["common_harness_match"]
    assert fresh["primary_elfs_equal"] == 197
    for label in ("approved", "rebuilt"):
        assert digest(common / f"v180-r1-e06-{label}") == digest(previous / f"v179-r1-e06-{label}")
    prior = V179 / "final-review-evidence"
    protocol = prior / "e06-relative-protocol.json"
    evidence = load(prior / "e06-relative-results.json")
    assert evidence["protocol_sha256"] == digest(protocol)
    assert all(digest(prior / f"e06-relative-{arm}.json") == checksum for arm, checksum in evidence["samples"].items())
    passed = evidence["results"]["AB"]
    link = load(prior / "e06-relative-link.json")
    assert evidence["relative_verdict"] == passed["verdict"] == "PASS"
    assert passed["ci95"] == link["relative_cpu"]["approved_v177_ab_ci95"]
    assert load(protocol)["rebuilt_sha256"] == digest(common / "v180-r1-e06-rebuilt")
    assert load(protocol)["approved_sha256"] == digest(common / "v180-r1-e06-approved")
    assert fresh["relative"]["v174/E06"]["cpu"] == "PRIOR_EXCEPTION_REVIEW"
    fresh["relative"]["v174/E06"]["cpu"] = "EQUIVALENT"
    counts = {metric: dict(Counter(row[metric] for row in fresh["relative"].values() if metric in row))
              for metric in ("cpu", "rss")}
    assert counts == {"cpu": {"EQUIVALENT": 189}, "rss": {"EQUIVALENT": 190}}
    b10 = load(V179.parent / "a3/b10-01/results.json")
    approval = load(prior / "b10-approval.json")
    assert approval["scope"] == "V179-r1/B10/same_c_storage/absolute_cpu" and not approval["equivalent_eligible"]
    assert b10["cpu"]["verdict"] == approval["verdict"] == "PERFORMANCE_FAIL"
    for artifact in ("native", "native.list.o"):
        assert digest(common / "b10" / artifact) == digest(V179.parent / "a3/b10-01" / artifact)
    return {"elf": fresh["primary_elfs_equal"], "relative": fresh["relative"], "counts": counts,
            "e06_relative_cpu_ci95": passed["ci95"], "b10_absolute": b10["cpu"], "b10_scope": approval["scope"]}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    r1 = ROOT / "target/native-v180/r1"
    frozen = r1 / "frozen"
    lock_path = V179 / "frozen/evidence/measurement-lock.json"
    lock = load(lock_path)
    release = load(V179 / "frozen/evidence/qualification.json")
    run = args.stage / "r1-measurements"
    fixtures = args.stage / "a4-clean-validation/gate-inputs"
    native = args.stage / "a4-product-inputs/native"
    hybrid = args.stage / "r1-hybrid-prep/bundle"
    compiler = hybrid / "payload/bin/pyrustc-native"
    assert load(hybrid / "payload/release.json") == load(frozen / "product-manifest.json")
    assert digest(compiler) == digest(V179 / "restore-01/compiler")
    gates = {name: audit_app(run / name, fixtures, frozen, lock_path, lock, release)
             for name in AUDIT["LABELS"]}
    counts = dict(Counter(item["verdict"] for row in gates.values() for item in row.values()))
    assert counts == {"PASS": 36}
    relative = audit_relative(run / "relative", frozen, lock)
    builds = audit_builds(run / "builds", frozen, native, hybrid)
    common = audit_common(r1 / "common-audit", compiler)
    soak_path = r1.parent / "a4/soak"
    soak = load(soak_path / "findings.json")
    assert load(soak_path / "protocol.json")["elf"] == digest(frozen / "a7a")
    assert soak["drained"]["delivered"] == 921600 and not soak["errors"]
    assert soak["idle"]["fd"] == soak["drained"]["fd"] == 10
    tcp = load(run / "legacy-native-tcp/tcp.json")
    assert not tcp["failed"] and tcp["candidate_elf"] == digest(frozen / "a7a")
    assert {len(arm) for arm in tcp["results"].values()} == {21}
    Q["dump"](args.out, {"app": gates, "counts": counts, "relative": relative, "builds": builds,
                         "common": common, "legacy_native_tcp": 21, "soak": soak})
    print("APP 36/36 and relative service 2/2 independently recalculated", flush=True)


if __name__ == "__main__":
    main()
