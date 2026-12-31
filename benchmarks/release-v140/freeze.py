"""Freeze candidate binaries and classify the 76 prior release gates."""
from argparse import ArgumentParser
from copy import deepcopy
from datetime import datetime, timezone
import os
from pathlib import Path

from harness import digest, dump, load


ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / "archive/releases/v1.3.0/RELEASE-BASELINE.json"
PREVIOUS = ROOT / "docs/benchmarks/evidence/v1.3.0/r1"
RUST = ("cpu", "rss", "p95", "throughput")
RELATIVE = ("cpu", "rss")
PRODUCT = {
    "bin/pyrustc-native": "compiler_sha256",
    "lib/libLLVM.so.19.1": "llvm_sha256",
    "service/composed.a": "legacy_http_host_sha256",
    "service/generalized.a": "common_http_host",
}


def binary(path, expected=None):
    actual = digest(path)
    if expected is not None and actual != expected:
        raise ValueError(f"{path}: expected {expected}, got {actual}")
    return {"path": str(path), "sha256": actual}


def freeze(output, previous, project_root, upstream, external_plan, revision):
    baseline = load(BASELINE)
    assert os.uname().release == "6.6.87.2-microsoft-standard-WSL2"
    previous_freeze = previous / "candidate/freeze.json"
    binary(previous_freeze, baseline["candidate_receipt_sha256"])
    projects = load(previous_freeze)["elf"]
    current = output / "candidate"
    elf = {}
    for name, checksum in baseline["frozen_service_elf_sha256"].items():
        project = projects[name]["project"]
        for member, expected in project.items():
            binary(project_root / name / member, expected)
        approved = binary(previous / "candidate" / f"{name}-native", checksum)
        candidate = binary(current / f"{name}-native")
        binary(current / f"{name}-hybrid", candidate["sha256"])
        elf[name] = {"programs": {"native": candidate, "approved": approved},
                     "elf_identical": candidate["sha256"] == checksum, "project": project}
    postgres = binary(current / "postgresql-native")
    binary(current / "postgresql-hybrid", postgres["sha256"])
    postgres_project = {
        file.relative_to(upstream).as_posix(): digest(file)
        for file in sorted(upstream.rglob("*")) if file.is_file()
    }

    product = {}
    for member, key in PRODUCT.items():
        old = baseline[key] if isinstance(baseline[key], str) else baseline[key]["sha256"]
        binary(previous / "candidate/native/payload" / member, old)
        new = digest(current / "native/payload" / member)
        binary(current / "hybrid/payload" / member, new)
        product[member] = {"candidate": new, "baseline": old, "identical": new == old}
    payloads = {}
    for profile in ("native", "hybrid"):
        file = current / profile / "payload/release.json"
        version = "v1.4.0" + ("-hybrid" if profile == "hybrid" else "")
        assert load(file)["version"] == version
        payloads[profile] = digest(file)

    candidate_receipt = current / "freeze.json"
    dump(candidate_receipt, {
        "source_revision": revision, "baseline_release": "v1.3.0",
        "baseline_manifest_sha256": digest(BASELINE), "product": product, "elf": elf,
        "installer_payloads": payloads,
        "legacy_inventory_archive_sha256": digest(output / "legacy/inventory.a"),
        "postgresql": {"program": postgres, "project": postgres_project,
                       "upstream_revision": "1035628427047e139ac263f4eed9a65387bca3c4"},
    })

    plan = load(PREVIOUS / "loopback-plan.json")
    assert plan["kernel"] == os.uname().release
    assert plan["candidate_receipt"] == baseline["candidate_receipt_sha256"]
    plan.update(id="v1.4.0-r1-loopback", relative_result_key="relative_v130",
                candidate_receipt=digest(candidate_receipt), frozen_utc=datetime.now(timezone.utc).isoformat())
    audit = []
    pending = {}
    paths = set()
    modes = {"loopback": "REMEASURE", "external": "REMEASURE"}

    def classify(group, name, metrics, asset):
        same = elf[asset]["elf_identical"]
        for metric in metrics:
            audit.append({"group": group, "workload": name, "metric": metric, "asset": asset,
                          "status": "EQUIVALENT" if same else modes["external" if group == "external" else "loopback"],
                          "candidate": elf[asset]["programs"]["native"]["sha256"],
                          "baseline": elf[asset]["programs"]["approved"]["sha256"]})
        return not same

    for name, workload in plan["pending"].items():
        asset = workload["asset"]
        measure = classify("rust", name, RUST, asset)
        programs = workload["programs"]
        if "approved" in programs:
            classify("relative_v130", name, RELATIVE, asset)
            programs["approved"] = elf[asset]["programs"]["approved"]
        programs["native"] = elf[asset]["programs"]["native"]
        for file in programs.values():
            binary(Path(file["path"]), file["sha256"])
            paths.add(file["path"])
        if measure:
            pending[name] = workload
    plan["pending"] = pending
    mixed = plan["mixed"]
    mixed["measure"] = classify("relative_v130", "mixed", RELATIVE, "a7a")
    mixed["programs"] = deepcopy(elf["a7a"]["programs"])
    for key in ("corpus", "driver"):
        binary(Path(mixed[key]["path"]), mixed[key]["sha256"])
        paths.add(mixed[key]["path"])

    ext_lock = load(PREVIOUS / "external-lock.json")
    binary(external_plan, ext_lock["full_plan_sha256"])
    external = load(external_plan)
    assert external["qualification"]["candidate"] == baseline["candidate_receipt_sha256"]
    external["qualification"].update(candidate=digest(candidate_receipt), network="python2llvm-v140-r1-external")
    changes = []
    for name, asset in {"APP01": "a7a", "APP06": "stock-4096", "APP07": "stock-2048"}.items():
        if classify("external", name, RUST, asset):
            changes.append(name)
        external["qualification"]["binaries"][name]["native"] = [
            f"/work/v140-r1/candidate/{asset}-native", elf[asset]["programs"]["native"]["sha256"],
        ]

    assert len(audit) == 76
    dump(output / "plan.json", plan)
    dump(output / "external-plan.json", external)
    dump(output / "impact.json", {
        "baseline": "v1.3.0", "candidate": digest(candidate_receipt),
        "loopback_plan_sha256": digest(output / "plan.json"),
        "external_plan_sha256": digest(output / "external-plan.json"),
        "external_workloads": changes, "gates": audit,
    })
    for name in ("plan.json", "external-plan.json", "impact.json", "candidate.sha256"):
        paths.add(str(output / name))
    with (output / "frozen-scoring.sha256").open("x", encoding="utf-8") as manifest:
        for file in sorted(paths):
            manifest.write(f"{digest(file)}  {file}\n")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for argument in ("output", "previous", "project_root", "upstream", "external_plan"):
        parser.add_argument(argument, type=Path)
    parser.add_argument("revision")
    freeze(**vars(parser.parse_args()))
