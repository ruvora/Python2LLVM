"""Compare Wide40 and a bounded Packed24 codec on the actual C table."""

import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess


def build(folder, label, backend, probe):
    copied = folder / label
    copied.mkdir(exist_ok=True)
    options = ["cc", "-O2", "-ffunction-sections", "-Wall", "-Wextra", "-Werror", "-I", backend]
    layout = ["-DPYR_STRDICT_PACKED_VALUES"] if label == "packed" else []
    subprocess.run([*options, "-DPYR_STRDICT_REFERENCE_VALUES", *layout, "-c", backend / "strdict_support.c",
                    "-o", copied / "table.o"], check=True)
    subprocess.run([*options, "-DPYR_REF_ELEMENT_EXPORTS", "-c", backend / "ref_list_support.c",
                    "-o", copied / "element.o"], check=True)
    subprocess.run([*options, "-DPYR_REFERENCE_LIST_STRINGS", "-c", backend / "string_support.c",
                    "-o", copied / "string.o"], check=True)
    binary = copied / "probe"
    subprocess.run([*options, probe, copied / "table.o", copied / "element.o",
                    copied / "string.o", "-Wl,--gc-sections", "-o", binary], check=True)
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=7)
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    here = Path(__file__).resolve()
    backend = here.parents[2] / "src/backend"
    probes = {label: build(folder, label, backend, here.with_name("reference_dict_table_layouts.c"))
              for label in ("wide", "packed")}
    os.sched_setaffinity(0, {args.cpu})
    count = 1 << 17
    results = {"cpu": args.cpu, "elements": count, "pairs": 7, "cases": {}}
    for mode, name in enumerate(("static", "owned", "shared")):
        samples = []
        for i in range(7):
            order = ("wide", "packed") if i % 2 == 0 else ("packed", "wide")
            sample = {label: json.loads(subprocess.check_output([probes[label], str(count), str(mode)]))
                      for label in order}
            assert sample["wide"]["checksum"] == sample["packed"]["checksum"]
            samples.append(sample)
        metrics = {label: {key: statistics.median(row[label][key] for row in samples) for key in samples[0][label]}
                   for label in probes}
        results["cases"][name] = {"median": metrics, "samples": samples}
        print(name, metrics, flush=True)
    (folder / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
