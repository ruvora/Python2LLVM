"""Freeze and run affected service gates using the approved workload drivers."""

from argparse import ArgumentParser
import gzip
import json
import os
from pathlib import Path
import runpy
from statistics import median
from types import SimpleNamespace

from catalogs import interval, run_sample
from harness import digest, dump, load, pin_pair, server
from run_confirmation import eligible


ROOT = Path(__file__).resolve().parents[2]
PREVIOUS = ROOT / "docs/benchmarks/evidence/v1.1.0"
ENVIRONMENT = ROOT / "archive/releases/v1.1.0/RELEASE-BASELINE.json"
CONTROLS = {"A8-A": "a8a", "A8-B": "a8b"}
REFERENCE = "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
CONDITIONS = {
    "cpu": ("cpu_per_request", "cpu_efficiency_lower", True),
    "rss": ("peak_rss_kib", "rss_ratio_upper", False),
    "p95": ("p95_ns", "p95_ratio_upper", False),
    "throughput": ("peak_eligible_throughput", "throughput_ratio_lower", True),
}


def freeze(args):
    prior = args.prior
    candidate = args.candidate
    history = args.history
    freeze_file = candidate / "freeze.json"
    receipt = load(freeze_file)
    approved = load(ENVIRONMENT)["frozen_service_elf_sha256"]
    old = load(PREVIOUS / "cpu-followup-scoring-lock.json")
    accepted = load(PREVIOUS / "cpu-followup-gates.json")
    baseline = prior / "v180/pyrustc-v180/evidence/prior"
    measurement = baseline / "measurement-lock.json"
    lock = load(measurement)
    qualification = load(baseline / "qualification.json")
    assert digest(measurement) == old["measurement_lock_sha256"]
    assert digest(history / REFERENCE) == old["app_reference_wire_sha256"]
    assert os.uname().release == old["original_kernel"]
    assert old["acceptance"]["bootstrap_seed"] == 1771501

    programs = {}
    for name, record in receipt["binaries"].items():
        native = candidate / name
        previous = prior / "s13-final" / name
        assert digest(native) == record["sha256"]
        assert digest(previous) == approved[name] == record["against_v110_sha256"]
        programs[name] = {"native": native, "approved": previous}

    for name in ("rust-a8", "rust-stock"):
        programs[name] = prior / name
    programs["rust-a7a"] = history / "target/native-v179/a1/controls-v3/a7a"
    assert digest(programs["rust-stock"]) == qualification["elf"]["rust"]["a7b"]
    assert digest(programs["rust-a7a"]) == qualification["elf"]["rust"]["a7a"]
    for name in CONTROLS:
        assert digest(programs["rust-a8"]) == old["suites"][f"{name}_after_fix"]["binary_sha256"]["rust"]

    pending, carried = {}, {}
    for name, original in lock["workloads"].items():
        initial = original.get("state", {}).get("initial_stock")
        asset = f"stock-{initial}" if initial else "a7a"
        previous = accepted["rows"][name]
        if receipt["binaries"][asset]["sha256"] == approved[asset]:
            assert all(gate["verdict"] == "PASS"
                       for group in ("rust", "relative") for gate in previous[group].values())
            carried[name] = {"elf": approved[asset], "asset": asset, "prior": previous}
            continue
        rust = programs["rust-stock" if initial else "rust-a7a"]
        if name == "APP08":
            rust = history / "target/native-v179/a3/s04-host-01/matched-hold/a7a"
            fixture = load(history / "target/native-v179/r1/frozen/evidence/app08-fixture.json")
            assert digest(rust) == fixture["matched_rust"]
            assert fixture["hold_before_first_and_later_chunks_ms"] == 300
        cpu = original["cpu_rss"]
        p95 = original["fixed_latency"]
        sat = original["saturation"]
        phases = {"cpu": [cpu["requests"], cpu["max_outstanding"], None],
                  "latency": [p95["requests"], p95["max_outstanding"], p95["rate_rps"]]}
        phases.update({f"sat{lanes}": [sat["requests_per_level"], lanes, None]
                       for lanes in sat["concurrency_levels"]})
        pending[name] = {
            "asset": asset, "initial": initial, "phases": phases,
            "slo_ns": sat["max_p95_ns"], "cpu_min_ns": cpu["minimum_process_cpu_ns"],
            "resets": 2 if name == "APP06" else 1,
            "relative_resets": 8 if name == "APP06" else 1,
            "relative_min_ns": 2_000_000_000 if name == "APP06" else cpu["minimum_process_cpu_ns"],
            "programs": {**programs[asset], "rust": rust},
            "order": [["native", "rust", "approved"] if row == "native_first"
                      else ["approved", "rust", "native"] for row in lock["timing"]["order"]],
            "aa_role": "approved", "aa_resets": 8 if name == "APP06" else 1,
        }
    for name, asset in CONTROLS.items():
        original = old["suites"][f"{name}_after_fix"]
        pending[name] = {
            "asset": asset, "phases": {"cpu": [8192, 4, None], **original["catalog_additional_phases"]},
            "slo_ns": original["catalog_slo_ns"], "cpu_min_ns": original["minimum_cpu_ns_per_arm"],
            "resets": original["fresh_processes_per_arm"],
            "programs": {"native": programs[asset]["native"], "rust": programs["rust-a8"]},
            "order": old["orders"][original["order"]], "aa_role": "rust",
            "aa_resets": original["fresh_processes_per_arm"],
        }
        assert original["requests_per_reset"] == 8192 and original["client_workers"] == 4
    for spec in pending.values():
        assert len(spec["order"]) == 30 and spec["order"].count(spec["order"][0]) == 15
        spec["programs"] = {role: {"path": str(path), "sha256": digest(path)}
                            for role, path in spec["programs"].items()}
    # The historical mixed workload uses the same flat legacy executable pair.
    historical = accepted["relative_mix"]
    original_a7a = prior / "v180/pyrustc-v180/bin/a7a"
    original_baseline = load(ROOT / "archive/releases/v1.0.0/RELEASE-BASELINE.json")
    original_sha256 = digest(original_a7a)
    assert original_sha256 == original_baseline["profiles"]["native-a7a"]
    assert "APP09" in carried and all(historical[metric]["verdict"] == "PASS" for metric in ("cpu", "rss"))
    dump(args.out, {
        "candidate": receipt, "candidate_receipt": digest(freeze_file),
        "v110_gate_receipt": digest(PREVIOUS / "cpu-followup-gates.json"),
        "kernel": old["original_kernel"], "cpus": [4, 6], "partition": "4-7",
        "container_memory": 4 * 1024**3, "limits": lock["limits"],
        "diagnostic": {"order": old["orders"]["diagnostics"], "minimum_inside": 6,
                       "range": [1 / 1.05, 1.05], "single_batch_per_workload": True},
        "history": str(history), "wire_sha256": digest(history / REFERENCE),
        "measurement_lock_sha256": digest(measurement),
        "historical_mixed": {"verdict": "EQUIVALENT", "prior": historical,
                             "current_and_v110_elf": approved["a7a"],
                             "original_v100_control": original_sha256},
        "carried": carried, "pending": pending,
    })


def process_runner(plan, name, spec, logs):
    history = Path(plan["history"])
    catalog = CONTROLS.get(name)
    wire = history / REFERENCE
    assert digest(wire) == plan["wire_sha256"]
    wire = load(wire)
    if not catalog:
        pilot = runpy.run_path(str(history / "scripts/pilot-v179-service.py"))
        measure = pilot["measure"]

    def run_one(role, condition, label):
        path = spec["programs"][role]["path"]
        if role == "rust":
            command = [path, *([catalog] if catalog else []), "{port}"]
        else:
            command = [path, "--listen", "127.0.0.1:{port}"]
        cpu = plan["cpus"][0]
        log = logs / (label + ".log")
        if catalog:
            return run_sample(command, catalog, log, cpu, *condition)
        measure.__globals__["arm_server"] = lambda *_: server(command, log, cpu)
        return measure(role, name, {"initial": spec["initial"]}, wire,
                       condition, log, cpu, retain_requests=True)

    return run_one


def cpu(rows, floor):
    elapsed = sum(row["cpu_ns"] for row in rows)
    if elapsed >= floor and all(eligible(row) for row in rows):
        return elapsed / sum(row["requests"] for row in rows)
    return None


def summary_cpu(rows, floor):
    return {"cpu_per_request": cpu(rows, floor),
            "peak_rss_kib": rows[0]["rss_kib"] if all(map(eligible, rows)) else None}


def score_arm(spec, role, sample, prefix):
    conditions = spec["phases"]
    n = spec["relative_resets"] if role == "approved" else spec["resets"]
    if role == "native":
        n = max(n, spec.get("relative_resets", n))
    main = [sample(role, conditions["cpu"], f"{prefix}-cpu-{index}") for index in range(n)]
    stats = summary_cpu(main[:spec["resets"]], spec["cpu_min_ns"])
    if "relative_min_ns" in spec and role != "rust":
        stats["relative_cpu"] = cpu(main[:spec["relative_resets"]], spec["relative_min_ns"])
    other = {}
    if role != "approved":
        already = {tuple(conditions["cpu"]): main[0]}
        for phase, condition in conditions.items():
            key = tuple(condition)
            if key not in already:
                already[key] = sample(role, condition, f"{prefix}-{phase}")
            other[phase] = already[key]
        if latency := other.get("latency"):
            stats["p95_ns"] = (latency["p95_ns"] if "p95_ns" in latency else latency["latency"]["p95_ns"]
                               ) if eligible(latency) and latency.get("latency", True) is not None else None
        speeds = []
        for phase, row in other.items():
            if phase == "latency" or not eligible(row):
                continue
            p95 = row.get("p95_ns") if "p95_ns" in row else (row.get("latency") or {}).get("p95_ns")
            if p95 is not None and p95 <= spec["slo_ns"]:
                speeds.append(row.get("throughput_rps") or row["valid"] * 1e9 / row["wall_ns"])
        stats["peak_eligible_throughput"] = max(speeds, default=None)
    return {"cpu_resets": main, "phases": {name: row for name, row in other.items()
                                          if name != "cpu" and row is not main[0]}}, stats


def decision(pairs, a, b, field, limit, lower):
    values = [(row[a].get(field), row[b].get(field)) for row in pairs]
    ratios = [num / denom for num, denom in values] if all(num and denom for num, denom in values) else []
    bounds = interval(ratios) if ratios else None
    verdict = "UNRESOLVED"
    if bounds:
        lo, hi = bounds
        passed = lo >= limit if lower else hi <= limit
        failed = hi < limit if lower else lo > limit
        if passed:
            verdict = "PASS"
        elif failed:
            verdict = "FAIL"
    return {"interval": bounds, "median": median(ratios) if ratios else None,
            "limit": limit, "verdict": verdict}


def check_programs(spec):
    for binary in spec["programs"].values():
        assert digest(binary["path"]) == binary["sha256"], binary["path"]


def run(args):
    plan = load(args.plan)
    name = args.name
    spec = plan["pending"][name]
    assert os.uname().release == plan["kernel"]
    pin_pair(*plan["cpus"])
    check_programs(spec)
    out = args.out / name
    out.mkdir()
    dump(out / "protocol.json", {"plan": digest(args.plan), "suite": spec, "kernel": plan["kernel"]})
    sample = process_runner(plan, name, spec, out)

    aa = plan["diagnostic"]
    ratio_band = aa["range"]
    role = spec["aa_role"]
    aa_floor = spec.get("relative_min_ns", spec["cpu_min_ns"])
    assert len(aa["order"]) == 8
    ratios = []
    raw_aa = out / "aa-samples.jsonl.gz"
    with gzip.open(raw_aa, "xt", encoding="utf-8") as raw:
        for index, order in enumerate(aa["order"], 1):
            scores = {}
            for arm in order:
                rows = [sample(role, spec["phases"]["cpu"], f"aa-{index:02}-{arm}-{step}")
                        for step in range(spec["aa_resets"])]
                raw.write(json.dumps({"round": index, "arm": arm, "samples": rows}) + "\n")
                scores[arm] = cpu(rows, aa_floor)
            ratios.append(scores["reference-a"] / scores["reference-b"] if all(scores.values()) else None)
            print(f"{name} A/A {index}/8", flush=True)
    inside = sum(value is not None and ratio_band[0] <= value <= ratio_band[1] for value in ratios)
    qualified = None not in ratios and inside >= aa["minimum_inside"]
    dump(out / "eligibility.json", {"inside": inside, "pairs": 8, "eligible": qualified,
                                    "ratios": ratios, "samples_sha256": digest(raw_aa)})
    check_programs(spec)
    if not qualified:
        dump(out / "results.json", {"status": "NOT_RUN", "reason": "A/A ineligible"})
        print(f"{name} A/A ineligible ({inside}/8)", flush=True)
        return

    latency_role = spec.get("latency_aa_role")
    latency_eligible = True
    if latency_role:
        latency_raw = out / "aa-latency-samples.jsonl.gz"
        latency_ratios = []
        with gzip.open(latency_raw, "xt", encoding="utf-8") as stream:
            for index, order in enumerate(aa["order"], 1):
                scores = {}
                for arm in order:
                    row = sample(latency_role, spec["phases"]["latency"], f"aa-latency-{index:02}-{arm}")
                    stream.write(json.dumps({"round": index, "arm": arm, "sample": row}) + "\n")
                    stats = row.get("latency")
                    scores[arm] = stats["p95_ns"] if stats and eligible(row) else None
                latency_ratios.append(scores["reference-a"] / scores["reference-b"]
                                      if all(scores.values()) else None)
                print(f"{name} p95 A/A {index}/8", flush=True)
        low, high = plan["latency_diagnostic_range"]
        inside = sum(ratio is not None and low <= ratio <= high for ratio in latency_ratios)
        latency_eligible = None not in latency_ratios and inside >= aa["minimum_inside"]
        dump(out / "latency-eligibility.json", {
            "inside": inside, "pairs": 8, "eligible": latency_eligible,
            "ratios": latency_ratios, "samples_sha256": digest(latency_raw),
        })
        if not latency_eligible:
            spec = {**spec, "phases": {key: condition for key, condition in spec["phases"].items()
                                      if key != "latency"}}

    pairs = []
    raw_file = out / "samples.jsonl.gz"
    with gzip.open(raw_file, "xt", encoding="utf-8") as raw:
        for index, order in enumerate(spec["order"], 1):
            stats = {}
            for role in order:
                observed, stats[role] = score_arm(spec, role, sample, f"pair-{index:02}-{role}")
                raw.write(json.dumps({"round": index, "arm": role, "samples": observed}) + "\n")
            raw.flush()
            pairs.append(stats)
            print(f"{name} scored {index}/30", flush=True)
    check_programs(spec)
    limits = plan["limits"]
    result = {
        "sample_sha256": digest(raw_file), "pairs": len(pairs),
        "rust": {
            metric: decision(pairs, "rust" if lower and metric == "cpu" else "native",
                             "native" if metric == "cpu" else "rust", field, limits[cap], lower)
            for metric, (field, cap, lower) in CONDITIONS.items()
        },
    }
    if not latency_eligible:
        result["rust"]["p95"].update(verdict="NOT_RUN", reason="p95 A/A ineligible")
    if "approved" in spec["programs"]:
        result[plan.get("relative_result_key", "relative_v110")] = {
            metric: decision(pairs, "native", "approved", field, limits[cap], False)
            for metric, field, cap in (("cpu", "relative_cpu", "relative_cpu_ratio_upper"),
                                      ("rss", "peak_rss_kib", "relative_rss_ratio_upper"))
        }
    dump(out / "results.json", result)
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    lock = sub.add_parser("freeze")
    for key in ("candidate", "prior", "history", "out"):
        lock.add_argument(f"--{key}", required=True, type=Path)
    measure = sub.add_parser("run")
    measure.add_argument("--name", required=True)
    for key in ("plan", "out"):
        measure.add_argument(f"--{key}", required=True, type=Path)
    args = parser.parse_args()
    {"freeze": freeze, "run": run}[args.command](args)
