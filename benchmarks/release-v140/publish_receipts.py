"""Prepare public review receipts after the isolated campaign finishes."""
from argparse import ArgumentParser
from hashlib import file_digest
import json
from pathlib import Path

RESULTS = (
    "gate-results.json", "paired-ratios.json", "installer-entrypoints.sha256", "followup-status.jsonl", "scoring-isolation.json", "scoring-restored.json",
    "postgresql-isolation.json", "postgresql-restored.json", "postgresql-smoke.json",
    "postgresql-eligibility.json", "postgresql-score.json", "postgresql-soak.json",
    "installer-verification.json", "common-elf-regression.json", "raw-linux.sha256",
    "soak-a7a.json", "soak-a7b.json", "soak-a8a.json", "soak-a8b.json",
)


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def collect(source, destination):
    result = source / "gate-results.json"
    if not result.is_file():
        raise FileNotFoundError(result)
    report = json.loads(result.read_text())
    freeze = destination / "candidate-freeze.json"
    assert report["candidate_receipt_sha256"] == digest(freeze)
    assert sum(sum(group.values()) for group in report["counts"].values()) == 80
    files = []
    for name in RESULTS:
        file = source / name
        if file.is_file():
            target = destination / name
            target.write_bytes(file.read_bytes().replace(b"\r\n", b"\n"))
            files.append(f"{digest(target)}  {name}")
    external = source / "external"
    if external.is_dir():
        index = destination / "raw-external.sha256"
        index.write_text("".join(f"{digest(item)}  {item.relative_to(source).as_posix()}\n"
                                 for item in sorted(external.rglob("*.json.gz"))), encoding="utf-8", newline="\n")
        files.append(f"{digest(index)}  {index.name}")
    (destination / "receipts.sha256").write_text("\n".join(files) + "\n", encoding="utf-8", newline="\n")

    lines = ["# v1.4.0-r1 measurement receipts", "",
             "| Scope | Pass | Equivalent | Fail | Unresolved | Other |",
             "| --- | ---: | ---: | ---: | ---: | ---: |"]
    labels = {"rust": "Loopback Rust-relative", "relative_v130": "v1.3.0-relative",
              "external": "External IPv4", "postgresql": "PostgreSQL"}
    for key, label in labels.items():
        counts = report["counts"][key]
        ordered = [counts.get(status, 0) for status in ("PASS", "EQUIVALENT", "FAIL", "UNRESOLVED")]
        values = [*ordered, sum(counts.values()) - sum(ordered)]
        lines.append("| " + " | ".join([label, *map(str, values)]) + " |")
    lines.extend(["", "The [gate table](gate-results.json) includes confidence bounds and sample references where available.",
                  "The [stage log](followup-status.jsonl) records incomplete or unsuccessful follow-up checks.",
                  "The raw sample files remain in the release evidence directory and Linux qualification volume.",
                  "Their checksums are recorded alongside these review receipts.", ""])
    (destination / "results.md").write_text("\n".join(lines), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    collect(args.source, args.destination)
