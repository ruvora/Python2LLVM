"""Diagnose V177 and V178 using the fixed, oracle-checked order corpus."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
from statistics import median
import time


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
MEASURE = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))
HASH = MEASURE["hash_file"]
MAPPING = re.compile(r"^[0-9a-f]+-[0-9a-f]+ (\S+) \S+ \S+ \S+(?: +(.+))?$")
FIELDS = ("Size", "Rss", "Pss", "Private_Dirty", "Anonymous")


def snapshot(pid, binary):
    proc = Path(f"/proc/{pid}")
    groups = {}
    for line in (proc / "smaps").read_text().splitlines():
        match = MAPPING.fullmatch(line)
        if match:
            perms, pathname = match.groups()
            if pathname == str(binary):
                name = "executable text" if "x" in perms else "executable data"
            elif pathname is None or pathname.startswith("[anon:"):
                name = "anonymous mappings"
            elif pathname.startswith("/"):
                name = "shared executable text" if "x" in perms else "shared file or data"
            else:
                name = pathname
            totals = groups.setdefault(name, dict.fromkeys(FIELDS, 0))
            continue
        key, sep, value = line.partition(":")
        if sep and key in FIELDS:
            totals[key] += int(value.split()[0])
    status = {}
    for line in (proc / "status").read_text().splitlines():
        key, _, value = line.partition(":")
        if key in ("VmRSS", "VmHWM", "RssAnon", "RssFile", "VmStk", "Threads"):
            status[key] = int(value.split()[0])
    return {
        "status": status,
        "smaps": groups,
        "smaps_rss_kib": sum(totals["Rss"] for totals in groups.values()),
        "fd_count": len(list((proc / "fd").iterdir())),
    }


def diagnosis(records):
    def smaps(rows, stage, name):
        return median(row["stages"][stage]["smaps"].get(name, {}).get("Rss", 0) for row in rows)

    result = {}
    for arm, rows in records.items():
        result[arm] = {
            stage: {
                "hwm_kib": median(row["stages"][stage]["status"]["VmHWM"] for row in rows),
                "smaps_rss_kib": median(row["stages"][stage]["smaps_rss_kib"] for row in rows),
                "executable_text_kib": smaps(rows, stage, "executable text"),
                "executable_data_kib": smaps(rows, stage, "executable data"),
                "shared_text_kib": smaps(rows, stage, "shared executable text"),
                "shared_data_kib": smaps(rows, stage, "shared file or data"),
                "heap_kib": smaps(rows, stage, "[heap]"),
                "stack_kib": smaps(rows, stage, "[stack]"),
                "anonymous_kib": smaps(rows, stage, "anonymous mappings"),
            }
            for stage in rows[0]["stages"]
        }
        result[arm]["cpu_ns_per_request"] = {
            kind: median(row["cpu_ns_per_request"][kind] for row in rows)
            for kind in rows[0]["cpu_ns_per_request"]
        }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("approved", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--requests", type=int, default=4096)
    args = parser.parse_args()
    assert args.requests > 0 and sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {2})
    args.out.mkdir(parents=True)
    binaries = {"v177": args.approved.resolve(), "v178": args.candidate.resolve()}
    corpus_file = ROOT / "target/native-v177/r177-s10-exploration.json"
    corpus = json.loads(corpus_file.read_bytes())
    mixed = corpus["groups"]["mixed"]
    groups = {str(status): [label for label in mixed if corpus["oracle"][label]["status"] == status]
              for status in (200, 422)}
    assert all(groups.values())
    schedules = (("v177", "v178"), ("v178", "v177"), ("v177", "v178"))
    records = {arm: [] for arm in binaries}
    for pair, schedule in enumerate(schedules):
        for arm in schedule:
            binary = binaries[arm]
            with MEASURE["server"](binary, ["native"] if arm == "v177" else [], args.out / f"{pair}-{arm}.log") as (port, pid):
                stages = {"ready": snapshot(pid, binary)}
                MEASURE["exchange"](port, groups["200"][0], corpus)
                stages["first"] = snapshot(pid, binary)
                cpus = {}
                for kind, labels in (*groups.items(), ("mixed", mixed)):
                    for label in labels:
                        MEASURE["exchange"](port, label, corpus)
                    before = MEASURE["cpu_times"](pid)
                    for index in range(args.requests):
                        MEASURE["exchange"](port, labels[index % len(labels)], corpus)
                    after = MEASURE["cpu_times"](pid)
                    assert before.keys() == after.keys()
                    cpus[kind] = sum(after[tid] - before[tid] for tid in before) / args.requests
                    stages[kind] = snapshot(pid, binary)
                time.sleep(0.5)
                stages["idle"] = snapshot(pid, binary)
            records[arm].append({"stages": stages, "cpu_ns_per_request": cpus})
        print(f"{pair + 1}/{len(schedules)} memory and request-class pairs", flush=True)
    summary = diagnosis(records)
    result = {"classification": "diagnostic", "elf": {arm: HASH(path) for arm, path in binaries.items()},
              "corpus": HASH(corpus_file), "requests_per_group": args.requests, "schedules": schedules,
              "records": records, "summary": summary}
    (args.out / "profile.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(summary, ensure_ascii=False))


if __name__ == "__main__":
    main()
