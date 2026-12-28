"""Compare adaptive and complete hash caches with unchanged application objects."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, rss_probe, run, save
from benchmark_reference_dicts import digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    folder = args.folder.resolve()
    out = args.output.resolve()
    out.mkdir(parents=True)
    source = Path(__file__).resolve().parents[2] / "src/backend/strdict_support.c"
    protocol = json.loads((folder / "protocol.json").read_text())
    names = ("delete-iterate-update", "compaction", "many-live", "small-range", "shared-retained")
    results = {"pairs": 7, "cpu": cpu_pin(), "source_sha256": digest(source), "cases": {}}
    cache_modes = ("adaptive", "full")
    for name in names:
        spec = protocol["cases"][name]
        count = spec["count"]
        apps = {}
        for mode, cache in zip(cache_modes, (1, 2)):
            variant = "packed" if spec["entry_stride"] == 48 else "wide"
            table = out / f"{variant}-{mode}.o"
            if not table.exists():
                packed = ["-DPYR_STRDICT_PACKED_VALUES"] if variant == "packed" else []
                subprocess.run(["cc", "-std=c11", "-O2", "-fPIC", "-ffunction-sections",
                                "-DPYR_STRDICT_REFERENCE_VALUES", f"-DPYR_STRDICT_CACHE_MODE={cache}",
                                *packed, "-c", source, "-o", table], check=True)
            objects = [obj for obj in sorted(folder.glob(f"{name}.*.o"))
                       if not obj.name.endswith(".strrefdict.o")]
            exe = out / f"{name}-{mode}"
            subprocess.run(["cc", "-pie", "-Wl,--gc-sections", folder / f"{name}.o",
                            *objects, table, "-o", exe], check=True)
            apps[mode] = [exe]
        samples = []
        for pair in range(results["pairs"]):
            row = {}
            for mode in cache_modes if pair % 2 == 0 else reversed(cache_modes):
                row[mode] = {"idle": run(apps[mode], 0), "work": run(apps[mode], count),
                             "rss": rss_probe(folder / "peak-rss", apps[mode], count)}
            for phase in ("idle", "work", "rss"):
                assert row["adaptive"][phase]["output"] == row["full"][phase]["output"]
            assert all(row[mode][phase]["status"] == 0 for mode in cache_modes for phase in ("idle", "work"))
            samples.append(row)
        results["cases"][name] = {
            "count": count, "elfs": {mode: digest(app[0]) for mode, app in apps.items()}, "samples": samples,
            "cpu_ns_median": {mode: median(row[mode]["work"]["cpu_ns"] - row[mode]["idle"]["cpu_ns"]
                                            for row in samples) for mode in cache_modes},
            "rss_kib_median": {mode: median(row[mode]["rss"]["peak_rss_kib"] for row in samples)
                               for mode in cache_modes},
        }
        save(out / "results.json", results)


if __name__ == "__main__":
    main()
