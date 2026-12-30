"""Record release checks from compact receipts while keeping request samples local."""

from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig")) if path.is_file() else None


def checksum(path):
    return sha256(path.read_bytes()).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8", newline="\n")


def record(evidence, report, output):
    freeze_path = evidence / "freeze.json"
    freeze = read(freeze_path)
    loopback = read(evidence / "loopback-final.json")
    if loopback:
        assert loopback["plan_sha256"] == checksum(evidence / "plan.json")
    installer = read(evidence / "installer-verification.json")
    if installer:
        assert installer["candidate_receipt_sha256"] == checksum(freeze_path)
    external_dir = evidence / "external"
    external = read(external_dir / "results.json")
    common = read(evidence / "common-elf-regression.json")
    stages = [json.loads(row) for row in (evidence / "postcheck-status.jsonl").read_text(
        encoding="utf-8-sig").splitlines()]
    states = {row["stage"]: row["status"] for row in stages if row["stage"] != "record"}
    counts = loopback["counts"] if loopback else {}
    soaks = {}
    for name, asset in (("a7a", "a7a"), ("a7b", "stock-4096"), ("a8a", "a8a"), ("a8b", "a8b")):
        row = read(evidence / f"soak-{name}.json")
        if row:
            assert row["binary"] == freeze["elf"][asset]["programs"]["native"]["sha256"]
            assert row["requests"] == row["rate"] * 1800
            soaks[name] = {"requests": row["requests"], "outcomes": row["outcomes"],
                           "unexpected": row["outcomes"].get("unexpected", 0),
                           "descriptors_restored": row["idle"]["fd"] == row["drained"]["fd"],
                           "peak_rss_kib": row["drained"]["VmHWM"], "binary": row["binary"]}
    group_status = {"rust": 44, "relative_v120": 20}
    perf_pass = all(counts.get(group, {}).get("PASS") == total for group, total in group_status.items())
    common_count = common.get("primary_elfs_equal") if common else None
    installer_count = (sum(len(profile["rebuilt_elf_sha256"]) for profile in installer["profiles"].values())
                       if installer else None)
    result = {
        "source_revision": freeze["source_revision"], "candidate_sha256": checksum(freeze_path),
        "loopback": loopback, "external": external, "common_elf_matches": common_count,
        "soak": soaks, "installer": installer, "installer_elf_matches": installer_count,
        "stages": states, "loopback_scoring_gate_pass": perf_pass,
    }
    if (evidence / "SHA256SUMS").is_file():
        result["artifact_checksums"] = (evidence / "SHA256SUMS").read_text().splitlines()
    write(output, result)

    lines = [
        "# v1.3.0-r1 qualification results", "",
        f"Frozen product source `{freeze['source_revision']}`.",
        "Counts derive from the completed records. Release approval remains pending.", "",
        "| Check | Result |", "| --- | --- |",
    ]
    for group, label in (("rust", "Rust-relative loopback"), ("relative_v120", "v1.2.0-relative loopback")):
        row = counts.get(group, {})
        entries = ", ".join(f"{count} {key}" for key, count in sorted(row.items()))
        lines.append(f"| {label} | {entries or 'Pending'} |")
    if external:
        for group, observed in external.items():
            gates = observed.get("rust") or {}
            checks = ", ".join(f"{metric} {gate['verdict']}" for metric, gate in gates.items())
            lines.append(f"| External {group} | {checks or observed.get('status', 'Pending')} |")
    lines.append(f"| Common ELF audit | {f'{common_count}/197' if common_count is not None else 'Pending'} |")
    lines.append(f"| Offline installer rebuilds | {f'{installer_count}/14' if installer_count is not None else 'Pending'} |")
    if soaks:
        total = sum(row["requests"] for row in soaks.values())
        errors = sum(row["unexpected"] for row in soaks.values())
        lines.append(f"| Stability | {total:,} scheduled requests across {len(soaks)} services, {errors} unexpected |")
    for stage in ("standalone", "distribution", "safety", "external", "stability"):
        lines.append(f"| {stage.capitalize()} runner | {states.get(stage, 'pending')} |")
    lines += ["", "[Gate decisions and checksums](final-evidence.json)."]
    report.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    record(args.evidence, args.report, args.output)
