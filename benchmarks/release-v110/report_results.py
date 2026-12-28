"""Render the release performance matrix from completed measurement records."""

from argparse import ArgumentParser
from collections import Counter
from pathlib import Path

from harness import digest, load


METRICS = ("cpu", "rss", "p95", "throughput")
APPS = [f"APP{index:02}" for index in range(1, 10)]
CATALOGS = ("a8a", "a8b")


def show(metric):
    if metric is None:
        return "Pending"
    label = metric["verdict"]
    bounds = metric["interval"]
    if bounds:
        return f"{label} ({bounds[0]:.2%}–{bounds[1]:.2%})"
    return label


def read_workload(formal, name):
    folder = formal / name
    if name in APPS:
        folder = folder / name
    summary = folder / "results.json"
    if not summary.exists():
        return {}, {}
    result = load(summary)
    assert digest(folder / "samples.jsonl.gz") == result["samples"], name
    assert load(folder / "protocol.json")["mode"] == "paired", name
    return result.get("against_rust", result.get("gates", {})), result.get("against_v180", {})


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    args = parser.parse_args()
    formal = args.stage / "formal"
    print("| Workload | CPU | Peak RSS | p95 | Valid throughput | CPU vs v1.0.0 | RSS vs v1.0.0 |")
    print("| --- | --- | --- | --- | --- | --- | --- |")
    totals = Counter()
    status = formal / "status"
    exits = dict(row.split() for row in status.read_text().splitlines()) if status.is_file() else {}
    for name in [*APPS, *CATALOGS]:
        rust, relative = read_workload(formal, name)
        cells = [show(rust.get(metric)) for metric in METRICS]
        if exits.get(name, "0") != "0":
            cells = ["Run error"] * len(METRICS)
        if name in APPS:
            totals.update(cell.split(" (")[0] for cell in cells)
            cells.extend(show(relative.get(metric)) for metric in ("cpu", "rss"))
        else:
            cells.extend(("—", "—"))
        print("|", " | ".join([name, *cells]), "|")
    official = args.stage / "relative-service"
    verdicts = {}
    if (official / "results.json").is_file():
        result = load(official / "results.json")
        assert digest(official / "samples.jsonl.gz") == result["samples"]
        verdicts = result["gates"]
    print("\nHistorical v1.0.0 relative service gates\n")
    for metric in ("cpu", "rss"):
        print(f"- {metric.upper()} {show(verdicts.get(metric))}")
    print("\nAPP01–APP09 (36 gates)\n")
    for category, count in sorted(totals.items()):
        print(f"- {category} {count}")


if __name__ == "__main__":
    main()
