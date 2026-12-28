"""Replay actual emitted, storage-only V168 workloads with Packed24."""

import argparse
import os
from pathlib import Path
import statistics
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import rss_probe, run, save
from benchmark_reference_dicts import digest
from measure_v166_relative import read


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stabilization", type=Path)
    parser.add_argument("--cpu", type=int, default=7)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    out = root / "packed-product-replay"
    out.mkdir(exist_ok=True)
    probe = root / "new/peak-rss"
    report = {"cpu": args.cpu, "pairs": 7, "cases": {},
              "compiler_sha256": digest(root / "refined/pyrustc-native")}
    original = read(root / "new/protocol.json")["cases"]
    for name in ("small-range", "many-live"):
        app = root / "refined/measurement-elfs" / name
        ir = Path(f"{app}.opt.ll").read_text()
        # These workloads use set and len only. Their generated code does not
        # address values in table rows or capture managed-reference results.
        assert "borrowed.value.slot" not in ir and "pyr_native_strrefdict_value(" not in ir
        support = [p for p in app.parent.glob(f"{app.name}.*.o") if not p.name.endswith(".strrefdict.o")]
        apps = {}
        for arm in ("wide", "packed"):
            exe = out / f"{name}-{arm}"
            table = root / f"layout-table/{arm}/table.o"
            subprocess.run(["cc", "-pie", "-Wl,--gc-sections", f"{app}.o", *support,
                            table, "-o", exe], check=True)
            apps[arm] = [exe]
        apps["indexmap"] = original[name]["apps"]["indexmap"]
        n = original[name]["count"]
        samples = []
        os.sched_setaffinity(0, {args.cpu})
        for i in range(report["pairs"]):
            order = tuple(apps)
            rotation = i % len(order)
            order = order[rotation:] + order[:rotation]
            row = {arm: {"empty": run(apps[arm], 0), "full": run(apps[arm], n),
                         "rss": rss_probe(probe, apps[arm], n, timeout=90)} for arm in order}
            assert len({data["full"]["output"] for data in row.values()}) == 1
            assert all(data["full"]["status"] == data["empty"]["status"] == 0 for data in row.values())
            samples.append(row)
        summary = {
            arm: {"cpu_ns": statistics.median(row[arm]["full"]["cpu_ns"] - row[arm]["empty"]["cpu_ns"]
                                            for row in samples),
                  "peak_rss_kib": statistics.median(row[arm]["rss"]["peak_rss_kib"] for row in samples)}
            for arm in apps
        }
        report["cases"][name] = {"input": n, "samples": samples, "median": summary,
                                 "elfs": {arm: digest(Path(command[0])) for arm, command in apps.items()}}
        save(out / "results.json", report)
        print(name, summary, flush=True)


if __name__ == "__main__":
    main()
