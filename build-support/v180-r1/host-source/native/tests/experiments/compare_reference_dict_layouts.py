"""Compare V168 array traffic for fixed row strides and split storage."""

import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    probe = (args.output / "reference-dict-layouts").resolve()
    subprocess.run(["cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror",
                    Path(__file__).with_suffix(".c").with_name("reference_dict_layouts.c"), "-o", probe],
                   check=True)
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    count = 1 << 20
    arms = [(width, separate) for width in (8, 16, 24, 40) for separate in (0, 1)]
    rows = {f"{width}B-{'split' if separate else 'row'}": [] for width, separate in arms}
    for trial in range(7):
        for width, separate in arms[trial:] + arms[:trial]:
            key = f"{width}B-{'split' if separate else 'row'}"
            sample = json.loads(subprocess.check_output(
                [probe, str(width), str(separate), str(count)]))
            rows[key].append(sample)
    checksums = {(sample["key_checksum"], sample["value_checksum"])
                 for samples in rows.values() for sample in samples}
    assert len(checksums) == 1, checksums
    metrics = ("array_bytes", "build_ns", "key_probe_ns", "value_probe_ns", "rss_kib")
    medians = {key: {metric: statistics.median(row[metric] for row in samples) for metric in metrics}
               for key, samples in rows.items()}
    (args.output / "results.json").write_text(json.dumps(
        {"scope": "same precomputed row sequence, synthetic string metadata, no hash or allocator churn",
         "cpu": cpu, "count": count, "medians": medians, "samples": rows}, indent=2) + "\n")
    for key, row in medians.items():
        print(key, row)


if __name__ == "__main__":
    main()
