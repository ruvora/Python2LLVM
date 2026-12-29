"""Execute one pre-registered confirmation suite and preserve its original samples."""

from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
import gzip
import json
import math
import os
from pathlib import Path
import runpy
import time

from catalogs import interval, run_sample
from harness import digest, dump, load, pin_pair, server


def auth_sample(pilot, wire, command, log, server_cpu, count, workers, rate):
    cases, expected = pilot["workload"]("APP03", wire)
    with server(command, log, server_cpu) as (port, _):
        for case, reply in zip(cases, expected):
            seen, *_ = pilot["status_and_body"](port, case, time.perf_counter_ns())
            assert pilot["comparable"](seen, case, reply)
        started = time.perf_counter_ns()

        def request(index, due):
            offset = index % len(cases)
            worker_start = time.perf_counter_ns() - due
            try:
                reply, first, done = pilot["status_and_body"](port, cases[offset], due)
            except (OSError, ValueError) as error:
                return {"due_ns": due - started, "dispatch_ns": worker_start, "error": type(error).__name__}
            return {"due_ns": due - started, "dispatch_ns": worker_start, "first_byte_ns": first,
                    "latency_ns": done, "status": reply["status"],
                    "valid": pilot["comparable"](reply, cases[offset], expected[offset])}

        with ThreadPoolExecutor(max_workers=workers) as pool:
            pending = []
            for index in range(count):
                due = started + index * 1_000_000_000 // rate
                remaining = due - time.perf_counter_ns()
                if remaining > 0:
                    time.sleep(remaining / 1e9)
                pending.append(pool.submit(request, index, due))
            events = [job.result() for job in pending]
    valid = [row["latency_ns"] for row in events if row.get("valid")]
    p95 = sorted(valid)[math.ceil(len(valid) * .95) - 1] if valid else None
    return {"requests": count, "valid": len(valid), "p95_ns": p95, "events": events}


def eligible(row):
    return row["valid"] == row["requests"] and not row.get("state_error")


def score(rows, metric, floor):
    if not all(map(eligible, rows)):
        return None
    if metric == "p95":
        return rows[0]["p95_ns"]
    if metric == "rss":
        return rows[0]["rss_kib"]
    cpu = sum(row["cpu_ns"] for row in rows)
    return cpu / sum(row["requests"] for row in rows) if cpu >= floor else None


def decision(ratios, metric, limits):
    lower = metric in ("cpu", "throughput")
    limit = limits[{"cpu": "cpu_efficiency_lower", "p95": "p95_upper",
                    "rss": "rss_upper", "relative_cpu": "relative_cpu_upper",
                    "throughput": "throughput_lower"}[metric]]
    bounds = interval(ratios) if ratios else None
    verdict = "UNRESOLVED"
    if bounds:
        lo, hi = bounds
        if lo >= limit if lower else hi <= limit:
            verdict = "PASS"
        elif hi < limit if lower else lo > limit:
            verdict = "FAIL"
    return {"interval": bounds, "limit": limit, "verdict": verdict}


def main():
    parser = ArgumentParser(description=__doc__)
    for key in ("stage", "history", "lock", "out"):
        parser.add_argument(f"--{key}", type=Path, required=True)
    parser.add_argument("--suite", required=True)
    parser.add_argument("--successor", type=Path)
    args = parser.parse_args()
    plan = load(args.lock)
    diagnostic = plan["diagnostics"].get(args.suite)
    suite = diagnostic["suite"] if diagnostic else args.suite
    spec = plan["suites"][suite]
    order = plan["orders"][diagnostic["order"] if diagnostic else spec["order"]]
    server_cpu, client_cpu = spec["cpu_affinity"]
    assert os.uname().release == plan["original_kernel"]
    pin_pair(server_cpu, client_cpu)
    stage, history = args.stage, args.history
    baseline = stage / "v180/pyrustc-v180"
    lock_file = baseline / "evidence/prior/measurement-lock.json"
    reference = history / "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
    assert digest(lock_file) == plan["measurement_lock_sha256"]
    assert digest(reference) == plan["app_reference_wire_sha256"]
    env = load(lock_file)["workloads"]
    expected = spec["binary_sha256"].copy()
    initial = spec.get("initial_stock")
    app = f"stock-{initial}" if initial is not None else "a7a"
    native, approved = stage / app, baseline / "bin" / app
    rust = history / "target/native-v179/a1/controls-v3/a7a"
    catalog = {"A8-A_after_fix": "a8a", "A8-B_after_fix": "a8b"}.get(suite)
    if catalog:
        receipt_file = args.successor
        receipt = load(receipt_file)
        member = receipt["binaries"][catalog]
        native = receipt_file.parent / member["path"]
        assert native.is_relative_to(receipt_file.parent) and ".." not in Path(member["path"]).parts
        expected["native"] = member["sha256"]
        rust = stage / "rust-a8"
    binaries = {"native": native, "candidate": native, "approved": approved, "rust": rust}
    assert {arm: digest(binaries[arm]) for arm in expected} == expected
    if not diagnostic:
        prerequisite = {"APP03": "APP03_same_Rust",
                        "historical_relative_cpu": "historical_same_v180"}.get(suite)
        prerequisite = plan.get("batch_prerequisites", {}).get(suite, prerequisite)
        if prerequisite and not load(args.out / prerequisite / "results.json")["eligible"]:
            folder = args.out / args.suite
            folder.mkdir()
            dump(folder / "results.json", {"status": "NOT_RUN", "reason": prerequisite})
            return

    folder = args.out / args.suite
    folder.mkdir(parents=True)
    dump(folder / "protocol.json", {"lock": digest(args.lock), "order": order, "suite": spec,
                                    "binaries": expected, "kernel": os.uname().release,
                                    "topology": {cpu: Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
                                                 .read_text().strip() for cpu in spec["cpu_affinity"]},
                                    "diagnostic": diagnostic,
                                    "successor_receipt": digest(args.successor) if catalog else None})
    count, workers, rate = (spec[k] for k in ("requests_per_reset", "client_workers", "offered_requests_per_second"))
    wire = load(reference)
    pilot = runpy.run_path(str(history / "scripts/pilot-v179-service.py"))
    measure = pilot["measure"]
    if suite == "historical_relative_cpu":
        corpus = history / "target/native-v177/r177-s10-exploration.json"
        assert digest(corpus) == spec["corpus_sha256"]
        historical = runpy.run_path(str(history / "scripts/measure-v178-v177-service.py"))
        corpus = load(corpus)
    if initial is not None:
        assert initial == env[suite]["state"]["initial_stock"]

    def command(role):
        if role in ("native", "candidate") or (role == "approved" and initial is None):
            return [binaries[role], "--listen", "127.0.0.1:{port}"]
        return [binaries[role], *([catalog] if catalog else []), "{port}"]

    def run_one(role, log):
        if suite == "APP03":
            return auth_sample(pilot, wire, command(role), log, server_cpu, count, workers, rate)
        if suite == "historical_relative_cpu":
            row = historical["measure"](binaries[role], [], log, corpus, count, cpu=server_cpu)
            return {**row, "requests": count, "valid": len(row["latency_ns"])}
        if catalog:
            return run_sample(command(role), catalog, log, server_cpu, count, workers)
        measure.__globals__["arm_server"] = lambda arm, _gate, _opts, out, cpu: server(command(arm), out, cpu)
        return measure(role, suite, {"initial": initial}, wire, (count, workers, rate), log,
                       server_cpu, retain_requests=True)

    raw_file = folder / "samples.jsonl.gz"
    pairs = []
    additional = spec.get("catalog_additional_phases")
    with gzip.open(raw_file, "xt", encoding="utf-8") as raw:
        for index, arms in enumerate(order, 1):
            pair = {}
            metrics = {}
            for arm in arms:
                role = diagnostic["binary_role"] if diagnostic else arm
                primary = [run_one(role, folder / f"{index:02}-{arm}-{reset}.log")
                           for reset in range(1, spec["fresh_processes_per_arm"] + 1)]
                results = {metric: score(primary, metric, spec["minimum_cpu_ns_per_arm"])
                           for metric in spec["metrics"] if not additional or metric in ("cpu", "rss")}
                if additional:
                    assert catalog and not diagnostic
                    phases = {phase: run_sample(command(role), catalog, folder / f"{index:02}-{arm}-{phase}.log",
                                                server_cpu, *condition) for phase, condition in additional.items()}
                    results["p95"] = score([phases["latency"]], "p95", None)
                    saturation = [primary[0], *(row for phase, row in phases.items() if phase.startswith("sat"))]
                    results["throughput"] = max(
                        (row["valid"] * 1e9 / row["wall_ns"] for row in saturation
                         if eligible(row) and row["p95_ns"] <= spec["catalog_slo_ns"]),
                        default=None,
                    )
                    pair[arm] = {"primary": primary, "phases": phases}
                else:
                    pair[arm] = primary
                metrics[arm] = results
            raw.write(json.dumps(pair) + "\n")
            raw.flush()
            pairs.append(metrics)
            print(args.suite, f"{index}/{len(order)}", flush=True)

    assert {arm: digest(binaries[arm]) for arm in expected} == expected
    result = {"sample_sha256": digest(raw_file), "pairs": len(pairs)}
    for metric in spec["metrics"]:
        if diagnostic:
            a, b = "reference-a", "reference-b"
        elif metric == "cpu":
            a, b = "rust", "native"
        elif metric == "relative_cpu":
            a, b = ("candidate" if suite == "historical_relative_cpu" else "native"), "approved"
        else:
            a, b = "native", "rust"
        valid = all(pair[a][metric] and pair[b][metric] for pair in pairs)
        ratios = [pair[a][metric] / pair[b][metric] for pair in pairs] if valid else []
        if diagnostic:
            low, high = diagnostic["symmetry_interval"]
            result.update(eligible=valid and sum(low <= v <= high for v in ratios) >= diagnostic["min_pairs_inside"],
                          ratios=ratios, inside=sum(low <= v <= high for v in ratios))
        else:
            result[metric] = decision(ratios, metric, plan["acceptance"])
    dump(folder / "results.json", result)
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
