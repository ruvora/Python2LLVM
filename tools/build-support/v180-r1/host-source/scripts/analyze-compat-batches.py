"""Summarize the BuildKit/rustc phase trace from an AOT module build."""

import argparse
import collections
import json
from pathlib import Path
import re


LINE = re.compile(r"^#\d+\s+([\d.]+)\s+(.*)$")
BATCH = re.compile(r"pyrustc-phase module-batch (\d+)/(\d+) modules=(\d+)$")
RUSTC = re.compile(r"time:\s+([\d.]+); rss:.*?\s+(\S+)$")
ARCHIVE = re.compile(r"pyrustc-phase artifact-sha256 ([\d.]+)s bytes=(\d+)")

# Use one level of rustc's nested spans. LLVM runs asynchronously during
# codegen_crate. The wait is listed separately and LLVM_passes is diagnostic.
FRONTEND = ("parse_crate", "expand_crate", "resolve_crate", "misc_checking_1",
            "type_check_crate", "MIR_checking", "misc_checking_3", "generate_crate_metadata")
CODEGEN = ("codegen_crate", "finish_ongoing_codegen")


def analyze(lines):
    batches = []
    current = None
    entry = None
    for line in lines:
        match = LINE.match(line)
        if not match:
            continue
        time, data = float(match[1]), match[2]
        new = BATCH.match(data)
        if new or data.startswith("pyrustc-phase module-batches-done"):
            if current:
                current["seconds"] = round(time - current["start"], 3)
                batches.append(current)
            current = ({"ordinal": int(new[1]), "total": int(new[2]), "modules": int(new[3]),
                        "start": time, "spans": collections.Counter(), "ast_start": None,
                        "ast_seconds": 0.0, "archive_bytes": 0, "digest_seconds": 0.0} if new else None)
            continue
        if not current and data.startswith("pyrustc-phase driver-start") and batches:
            entry = {"start": time, "spans": collections.Counter(), "end": time}
        rustc = RUSTC.match(data)
        if current:
            if rustc:
                current["spans"][rustc[2]] += float(rustc[1])
            elif data.startswith("pyrustc-phase rust-ast-start "):
                current["ast_start"] = float(data.split()[2].rstrip("s"))
            elif data.startswith("pyrustc-phase rust-ast-done ") and current["ast_start"] is not None:
                current["ast_seconds"] = float(data.split()[2].rstrip("s")) - current["ast_start"]
            elif archive := ARCHIVE.match(data):
                current["digest_seconds"] += float(archive[1])
                current["archive_bytes"] += int(archive[2])
        elif entry:
            if rustc:
                entry["spans"][rustc[2]] += float(rustc[1])
                entry["end"] = time
            elif archive := ARCHIVE.match(data):
                entry["digest_seconds"] = float(archive[1])
                entry["output_bytes"] = int(archive[2])
                entry["end"] = time
                break
    if not batches or len(batches) != batches[0]["total"]:
        raise ValueError("the trace does not contain all module batches")
    spans = collections.Counter()
    for batch in batches:
        spans.update(batch["spans"])
    total = sum(batch["seconds"] for batch in batches)
    groups = {"rustc_upper_frontend": sum(spans[name] for name in FRONTEND),
              "rustc_codegen_and_wait": sum(spans[name] for name in CODEGEN),
              "rustc_rlib_link": spans["link"],
              "pyrustc_ast_injection": sum(batch["ast_seconds"] for batch in batches),
              "archive_digest": sum(batch["digest_seconds"] for batch in batches)}
    groups["other_or_uninstrumented"] = total - sum(groups.values())
    if entry:
        entry["seconds_approx"] = round(entry["end"] - entry["start"], 3)
    return {"batch_seconds_approx": total, "source_modules": sum(batch["modules"] for batch in batches),
            "archives_bytes": sum(batch["archive_bytes"] for batch in batches),
            "groups_seconds_approx": groups, "rustc_raw_inclusive_spans": spans,
            "entrypoint": entry, "batches": batches}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report = analyze(args.log.read_text(encoding="utf-8").splitlines())
    with args.output.open("x", encoding="utf-8", newline="\n") as output:
        json.dump(report, output, indent=2)
        output.write("\n")


if __name__ == "__main__":
    main()
