"""Direct paired V166 regression statistics after rebuilding and checking ELF identity."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

from benchmark import cpu_pin, rss_probe, run, save, summarize
from regress_v164 import retain_output_hash
from verify_v166_baseline import baseline_cases

sys.path.insert(0, str(Path(__file__).with_name("experiments")))
from strdict_independent_calls import NATIVE_WRAPPER


def read(path):
    return json.loads(path.read_text())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def rebuild_independent(archive, compiled, output):
    document = Path(f"{compiled}.ll").read_text()
    [kernel] = re.findall(r"^define internal \{ i64, i32, i32 \} @(\w+_kernel)\(i64 ", document, re.M)
    [source] = re.findall(r"call void @pyr_native_strdict_key_error\(ptr @(\d+),", document)
    wrapper = NATIVE_WRAPPER.replace("KERNEL", kernel).replace("SOURCE", source)
    ir = output / "independent.ll"
    ir.write_text(document.replace("define i32 @main()", "define internal i32 @main()") + wrapper)
    opt = output / "independent.opt.ll"
    obj = output / "independent.o"
    elf = output / "independent"
    subprocess.run(["opt-19", "-S", "-passes=default<O2>", ir, "-o", opt], check=True)
    subprocess.run(["llc-19", "-filetype=obj", "-relocation-model=pic", opt, "-o", obj], check=True)
    subprocess.run(["cc", "-O2", archive / "main.c", archive / "driver.o",
                    obj, f"{compiled}.strdict.o", "-o", elf], check=True)
    return elf


def workloads(root, archive, rebuilt, output):
    list_index = read(root / "native-v164/approved-release/audit/candidate-audit.json")["list_elfs"]
    for label, _, _, n, rss, _, _ in baseline_cases(root):
        floor = 20_000_000 if label.startswith(("string-", "indexed-")) else 50_000_000
        if label.startswith("list-"):
            key = label[5:]
            data = read(root / "native-v164" / list_index[key]["raw_measurements"])
            n = data["elements"] if key == "grow-and-scan" else data["cases"][key]["n"]
        yield (f"v165/{label}", archive / "v165" / label, rebuilt / "v165" / label,
               n, n, rss, floor, 15)
    duration = read(archive / "final-duration/results.json")["cases"]
    for group in ("final-primary", "final-targets", "final-long"):
        for key, row in read(archive / group / "results.json")["cases"].items():
            n = 0 if key == "long-lookups" else duration.get(key, row)["n"]
            samples = 30 if key == "retained" else 15
            yield (f"{group}/{key}", archive / group / key, rebuilt / group / key,
                   n, row["n"], True, 20_000_000, samples)
    special = archive / "independent-final"
    independent = read(special / "results.json")
    elf = rebuild_independent(special, rebuilt / "independent-final/original", output)
    assert sha(special / "native") == independent["elf_sha256"]["native"]
    yield ("independent-final/long-lookups", special / "native", elf,
           independent["calls"], independent["calls"], True, independent["cpu_floor_ns"], 15)


def measure(probe, before, after, count, rss_count, memory, floor, samples):
    pairs, peaks = [], []
    for trial in range(samples):
        order = ("v166", "v167") if trial % 2 == 0 else ("v167", "v166")
        apps = {"v166": before, "v167": after}
        if count:
            pair = {key: [retain_output_hash(run([apps[key]], size)) for size in (0, count)] for key in order}
            assert [(r["status"], r["output_sha256"]) for r in pair["v166"]] == [
                (r["status"], r["output_sha256"]) for r in pair["v167"]
            ]
            assert all(row["status"] == 0 for row in pair["v167"])
            pairs.append(pair)
        if memory:
            peak = {key: retain_output_hash(rss_probe(probe, [apps[key]], rss_count, timeout=120)) for key in order}
            assert peak["v166"]["output_sha256"] == peak["v167"]["output_sha256"]
            peaks.append(peak)
    result = {"cpu_samples": pairs, "rss_samples": peaks}
    if pairs:
        result["cpu"] = cpu_result(pairs, floor)
    if peaks:
        result["rss"] = summarize([row["v167"]["peak_rss_kib"] / row["v166"]["peak_rss_kib"]
                                   for row in peaks], 1.10, False)
    return result


def cpu_result(pairs, floor):
    times = [{key: app[1]["cpu_ns"] - app[0]["cpu_ns"] for key, app in row.items()} for row in pairs]
    minimum = min(min(row.values()) for row in times)
    metric = (summarize([row["v167"] / row["v166"] for row in times], 1.05, False)
              if minimum >= floor else {"verdict": "MEASUREMENT_UNRESOLVED"})
    return {**metric, "minimum_ns": minimum}


def confirm(probe, before, after, original, count, floor):
    # One confirmation set for indeterminate CPU comparisons. The first RSS
    # set is retained. All same-input CPU pairs participate in the decision.
    row = dict(original)
    row["floor_ns"] = floor
    if "cpu" not in original:
        return row
    pairs = original["cpu_samples"]
    row["cpu"] = cpu_result(pairs, floor)
    if row["cpu"]["verdict"] != "MEASUREMENT_UNRESOLVED":
        return row
    minimum = row["cpu"]["minimum_ns"]
    if minimum <= 0:
        return row
    factor = 1 if minimum >= floor else (floor + minimum - 1) // minimum + 1
    added = measure(probe, before, after, count * factor, 0, False, floor, 15)["cpu_samples"]
    row["confirmation_count"] = count * factor
    row["confirmation_cpu_samples"] = added
    row["cpu"] = cpu_result(pairs + added if factor == 1 else added, floor)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rebuilt", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--confirm-from", type=Path)
    args = parser.parse_args()
    root = Path("target").resolve()
    archive = root / "native-v166/final-stability"
    rebuilt = args.rebuilt.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    audit = read(rebuilt / "regression.json")
    assert len(audit["cases"]) == 71
    assert all(row["elf_identical"] for row in audit["cases"].values())
    report = {"cpu": cpu_pin(), "compiler_sha256": audit["compiler_sha256"], "cases": {}}
    original = read(args.confirm_from) if args.confirm_from else None
    if original:
        report["confirmation_source"] = str(args.confirm_from)
    probe = root / "native-v160/stabilized-bench/peak-rss"
    for name, before, after, count, rss_count, memory, floor, samples in workloads(root, archive, rebuilt, output):
        hashes = {"v166_sha256": sha(before), "v167_sha256": sha(after)}
        if original:
            previous = original["cases"][name]
            assert all(previous[key] == digest for key, digest in hashes.items()), name
            assert previous["count"] == count and previous["rss_count"] == rss_count
            values = confirm(probe, before, after, previous, count, floor)
        else:
            values = measure(probe, before, after, count, rss_count, memory, floor, samples)
        report["cases"][name] = {**hashes, "count": count, "rss_count": rss_count,
                                 "floor_ns": floor, **values}
        save(output / "relative.json", report)
        print(name, {key: values[key]["verdict"] for key in ("cpu", "rss") if key in values}, flush=True)


if __name__ == "__main__":
    main()
