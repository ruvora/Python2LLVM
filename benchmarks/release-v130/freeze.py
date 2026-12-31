"""Freeze v1.3.0 release artifacts and the approved loopback measurement inputs."""

from argparse import ArgumentParser
from datetime import datetime, timezone
import os
from pathlib import Path

from harness import digest, dump, load


ROOT = Path(__file__).resolve().parents[2]
EVIDENCE = ROOT / "docs/benchmarks/evidence"
BASELINE = ROOT / "archive/releases/v1.2.0/RELEASE-BASELINE.json"
WIRE = "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
RUST_LEGACY = "target/native-v179/a1/controls-v3/a7a"
RUST_HOLD = "target/native-v179/a3/s04-host-01/matched-hold/a7a"
MIX_CORPUS = "target/native-v177/r177-s10-exploration.json"
MIX_DRIVER = "scripts/measure-v178-v177-service.py"


def binary(path, approved=None):
    sha256 = digest(path)
    if approved is not None and sha256 != approved:
        raise ValueError(f"Digest mismatch for {path}: expected {approved}, got {sha256}")
    return {"path": str(path), "sha256": sha256}


def freeze(root, prior, approved_dir, history, source_revision):
    candidate = root / "candidate"
    baseline = load(BASELINE)
    old = load(EVIDENCE / "v1.1.0/cpu-followup-scoring-lock.json")
    inputs = prior / "v180/pyrustc-v180/evidence/prior"
    measurement = binary(inputs / "measurement-lock.json", old["measurement_lock_sha256"])
    lock = load(measurement["path"])
    qualification = load(inputs / "qualification.json")
    env = load(prior / "wsl-isolation-02/plan.json")
    assert os.uname().release == env["kernel"] == old["original_kernel"]
    assert (env["isolated_cpus"], env["server_cpu"], env["client_cpu"]) == ([4, 5, 6, 7], 4, 6)
    wire = binary(history / WIRE, old["app_reference_wire_sha256"])
    project_lock = load(EVIDENCE / "v1.2.0/s01/candidate-freeze.json")["binaries"]

    assets = {}
    for name, previous in baseline["frozen_service_elf_sha256"].items():
        project = prior / "apps" / name
        for member, sha in project_lock[name]["project"].items():
            binary(project / member, sha)
        programs = {"native": binary(candidate / f"{name}-native"),
                    "approved": binary(approved_dir / name, previous)}
        checksum = programs["native"]["sha256"]
        binary(candidate / f"{name}-hybrid", checksum)
        assets[name] = {"programs": programs, "elf_identical": checksum == previous,
                        "project": project_lock[name]["project"]}

    payload = candidate / "native/payload"
    hybrid = candidate / "hybrid/payload"
    manifest = load(payload / "release.json")
    hybrid_manifest = load(hybrid / "release.json")
    assert manifest["version"] == "v1.3.0"
    assert hybrid_manifest["version"] == "v1.3.0-hybrid"
    assert manifest["files"] == {key: value for key, value in hybrid_manifest["files"].items()
                                 if not key.startswith("hybrid/")}
    product = {}
    for member, previous in {
        "bin/pyrustc-native": baseline["compiler_sha256"],
        "lib/libLLVM.so.19.1": baseline["llvm_sha256"],
        "service/generalized.a": baseline["common_http_host"]["sha256"],
        "service/composed.a": baseline["legacy_http_host_sha256"],
    }.items():
        current = binary(payload / member)
        binary(hybrid / member, current["sha256"])
        product[member] = {"candidate": current["sha256"], "baseline": previous,
                           "identical": current["sha256"] == previous}
    inventory = root / "legacy/inventory.a"
    receipt = {"legacy_inventory_archive_sha256": digest(inventory), "source_revision": source_revision, "baseline_release": baseline["release"],
               "baseline_manifest_sha256": digest(BASELINE), "product": product, "elf": assets,
               "installer_payloads": {"native": digest(payload / "release.json"),
                                      "hybrid": digest(hybrid / "release.json")}}
    dump(candidate / "freeze.json", receipt)

    legacy = binary(history / RUST_LEGACY, qualification["elf"]["rust"]["a7a"])
    stock = binary(prior / "rust-stock", qualification["elf"]["rust"]["a7b"])
    hold_lock = load(history / "target/native-v179/r1/frozen/evidence/app08-fixture.json")
    assert hold_lock["hold_before_first_and_later_chunks_ms"] == 300
    hold = binary(history / RUST_HOLD, hold_lock["matched_rust"])
    pending = {}
    for name, original in lock["workloads"].items():
        initial = original.get("state", {}).get("initial_stock")
        asset = f"stock-{initial}" if initial else "a7a"
        cpu, p95, sat = (original[phase] for phase in ("cpu_rss", "fixed_latency", "saturation"))
        phases = {"cpu": [cpu["requests"], cpu["max_outstanding"], None],
                  "latency": [p95["requests"], p95["max_outstanding"], p95["rate_rps"]]}
        phases.update({f"sat{lanes}": [sat["requests_per_level"], lanes, None]
                       for lanes in sat["concurrency_levels"]})
        control = hold if name == "APP08" else stock if initial else legacy
        pending[name] = {
            "asset": asset, "initial": initial, "phases": phases,
            "slo_ns": sat["max_p95_ns"], "cpu_min_ns": cpu["minimum_process_cpu_ns"],
            "resets": 2 if name == "APP06" else 1,
            "relative_resets": 8 if name == "APP06" else 1,
            "relative_min_ns": 2_000_000_000 if name == "APP06" else cpu["minimum_process_cpu_ns"],
            "programs": {**assets[asset]["programs"], "rust": control},
            "order": [["native", "rust", "approved"] if arm == "native_first"
                      else ["approved", "rust", "native"] for arm in lock["timing"]["order"]],
            "aa_role": "approved", "aa_resets": 8 if name == "APP06" else 1,
            "latency_aa_role": "rust" if name == "APP03" else None,
        }
    for name, asset in (("A8-A", "a8a"), ("A8-B", "a8b")):
        original = old["suites"][f"{name}_after_fix"]
        assert original["requests_per_reset"] == 8192 and original["client_workers"] == 4
        pending[name] = {
            "asset": asset, "phases": {"cpu": [8192, 4, None], **original["catalog_additional_phases"]},
            "slo_ns": original["catalog_slo_ns"], "cpu_min_ns": original["minimum_cpu_ns_per_arm"],
            "resets": original["fresh_processes_per_arm"],
            "programs": {"native": assets[asset]["programs"]["native"],
                         "rust": binary(prior / "rust-a8", original["binary_sha256"]["rust"])},
            "order": old["orders"][original["order"]], "aa_role": "rust",
            "aa_resets": original["fresh_processes_per_arm"],
        }
    for spec in pending.values():
        assert len(spec["order"]) == 30 and spec["order"].count(spec["order"][0]) == 15
    assert len(pending) == 11 and len([s for s in pending.values() if "approved" in s["programs"]]) == 9
    mixed_protocol = load(history / "target/native-v179/r1/relative-service-01/protocol.json")
    mixed_order = mixed_protocol["order"]
    assert len(mixed_order) == 30 and mixed_order.count(["candidate", "approved"]) == 15
    corpus = binary(history / MIX_CORPUS, env["inputs"]["corpus"])
    assert corpus["sha256"] == mixed_protocol["corpus"]
    mixed = {"programs": assets["a7a"]["programs"], "corpus": corpus,
             "driver": binary(history / MIX_DRIVER, env["inputs"]["driver"]),
             "order": mixed_order, "requests": env["requests"]["ENV-13"],
             "minimum_cpu_ns": env["minimum_server_cpu_ns"], "warmup_seconds": 1.1}
    assert mixed["requests"] == 49152 and env["warmup_seconds_after_reference_requests"] == 1.1
    dump(root / "plan.json", {
        "id": "v1.3.0-r1-loopback", "frozen_utc": datetime.now(timezone.utc).isoformat(),
        "candidate_receipt": digest(candidate / "freeze.json"),
        "measurement_lock_sha256": measurement["sha256"],
        "history": str(history), "wire_sha256": wire["sha256"], "limits": lock["limits"],
        "environment_receipt": digest(prior / "wsl-isolation-02/plan.json"),
        "kernel": env["kernel"], "cpus": [4, 6], "partition": "4-7",
        "container_memory": env["container_memory_limit_bytes"],
        "diagnostic": {"order": env["orders"], "minimum_inside": env["min_pairs_inside"],
                       "range": env["symmetry_interval"]},
        "latency_diagnostic_range": load(prior / "wsl-environment-01/lock.json")[
            "diagnostics"]["APP03_same_Rust"]["symmetry_interval"],
        "relative_result_key": "relative_v120", "mixed": mixed,
        "pending": {name: pending[name] for name in ("A8-A", "A8-B", "APP06", "APP07", "APP01", "APP02",
                                                     "APP03", "APP04", "APP05", "APP09", "APP08")},
    })


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("prior", type=Path)
    parser.add_argument("approved", type=Path)
    parser.add_argument("history", type=Path)
    parser.add_argument("source_revision")
    args = parser.parse_args()
    freeze(args.root, args.prior, args.approved, args.history, args.source_revision)
