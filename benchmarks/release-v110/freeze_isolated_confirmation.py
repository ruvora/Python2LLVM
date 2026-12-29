"""Freeze the release confirmation on the scoped ENV-07 to ENV-14 evidence."""

from argparse import ArgumentParser
from datetime import datetime, timezone
from pathlib import Path
import os

from harness import digest, dump, load


def checked_result(result_dir, samples_hash):
    result_path = result_dir / "results.json"
    result = load(result_path)
    assert result["eligible"] and result["inside"] == result["pairs"] == 8
    assert digest(result_dir / "samples.jsonl.gz") == result[samples_hash]
    return result_path, result


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    original = args.stage / "wsl-environment-01/lock.json"
    plan = load(original)
    assert os.uname().release == plan["original_kernel"]
    isolation = args.stage / "wsl-isolation-02"
    mixed_plan = load(isolation / "plan.json")
    assert mixed_plan["previous_lock_sha256"] == digest(original)
    assert mixed_plan["isolated_cpus"] == [4, 5, 6, 7]
    assert mixed_plan["server_cpu"] == 4 and mixed_plan["client_cpu"] == 6
    assert mixed_plan["container_memory_limit_bytes"] == 4 * 1024**3
    assert mixed_plan["image"] == plan["image_id"]
    assert mixed_plan["requests"]["ENV-13"] == 49152
    assert mixed_plan["warmup_seconds_after_reference_requests"] == 1.1
    assert mixed_plan["minimum_server_cpu_ns"] == 1_000_000_000
    prior_auth = args.stage / "wsl-isolation-01/APP03_same_Rust/APP03_same_Rust"
    auth_path, auth = checked_result(prior_auth, "sample_sha256")
    auth_protocol = load(prior_auth / "protocol.json")
    assert auth_protocol["lock"] == digest(original)
    assert auth_protocol["suite"] == plan["suites"]["APP03"]
    assert auth_protocol["binaries"] == plan["suites"]["APP03"]["binary_sha256"]
    mixed_path, mixed = checked_result(isolation / "ENV-13", "samples_sha256")
    assert mixed["requests_per_arm"] == 49152 and mixed["minimum_cpu_ok"]

    receipt = load(args.candidate / "freeze.json")
    for name, binary in receipt["binaries"].items():
        assert binary["path"] == name and digest(args.candidate / name) == binary["sha256"]
    # The authentication and historical service evidence belongs to the
    # previously tested A7-A executable.
    auth_spec = plan["suites"]["APP03"]
    a7a = receipt["binaries"]["a7a"]["sha256"]
    assert auth_spec["binary_sha256"]["native"] == a7a
    mixed_spec = plan["suites"]["historical_relative_cpu"]
    assert mixed_spec["binary_sha256"]["candidate"] == a7a
    assert mixed_spec["binary_sha256"]["approved"] == mixed_plan["inputs"]["binary"]
    assert mixed_spec["corpus_sha256"] == mixed_plan["inputs"]["corpus"]
    mixed_spec.update(cpu_affinity=[4, 6], requests_per_reset=49152)

    for suite in ("APP06", "APP07"):
        spec = plan["suites"][suite]
        spec["binary_sha256"]["native"] = receipt["binaries"][f"stock-{spec['initial_stock']}"]["sha256"]
    for name, spec in plan["suites"].items():
        assert spec["cpu_affinity"] == [4, 6], name
        order = plan["orders"][spec["order"]]
        assert len(order) == 30 and order.count(order[0]) == 15
    for suite in ("APP01", "APP06"):
        plan["diagnostics"][f"{suite}_same_v180"] = {
            "suite": suite, "binary_role": "approved", "order": "diagnostics",
            "symmetry_interval": [1 / 1.05, 1.05], "min_pairs_inside": 6,
        }
    plan["batch_prerequisites"] = {"APP01": "APP01_same_v180", "APP06": "APP06_same_v180"}
    plan["acceptance"]["throughput_lower"] = 0.90
    for name in ("A8-A_after_fix", "A8-B_after_fix"):
        spec = plan["suites"][name]
        spec["metrics"] += ["p95", "throughput"]
        spec["catalog_additional_phases"] = {
            "latency": [1536, 16, 512], "sat1": [8192, 1], "sat16": [8192, 16],
        }
        spec["catalog_slo_ns"] = 25_000_000
    plan.update(id="v1.1.0-r1-isolated-confirmation", status="preregistered_unexecuted",
                frozen_utc=datetime.now(timezone.utc).isoformat(),
                candidate_source=receipt["source_revision"], candidate_receipt_sha256=digest(args.candidate / "freeze.json"),
                previous_lock_sha256=digest(original), env13_plan_sha256=digest(isolation / "plan.json"))
    plan["scoped_prerequisites"] = {
        "APP03": {"result": digest(auth_path), "raw": auth["sample_sha256"]},
        "historical_relative_cpu": {"result": digest(mixed_path), "raw": mixed["samples_sha256"]},
    }
    dump(args.out / "lock.json", plan)
    for name, result in (("APP03_same_Rust", auth), ("historical_same_v180", mixed)):
        destination = args.out / name
        destination.mkdir()
        dump(destination / "results.json", result)


if __name__ == "__main__":
    main()
