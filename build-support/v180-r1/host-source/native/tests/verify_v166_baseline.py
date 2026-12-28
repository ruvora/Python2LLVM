"""Compare V166-generated applications with the approved V165 measurements."""

import argparse
import hashlib
from pathlib import Path
import subprocess

from benchmark import cpu_pin, rss_probe, run, save, summarize
from regress_v164 import cases, read, retain_output_hash


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def baseline_cases(root):
    v164 = root / "native-v164"
    approved = root / "native-v165/evidence"
    for group, name, source, previous, _, n, rss, barrier in cases(root):
        section = "indexed" if group == "indexed" else "inherited"
        key = f"{group}-{name}"
        measured = approved / f"release-v164-{section}" / key
        yield key, source, measured, n, rss, previous.parent if barrier else None, None
    lists = read(v164 / "approved-release/audit/candidate-audit.json")["list_elfs"]
    for name, row in lists.items():
        measured = approved / "release-v164-lists" / name
        yield f"list-{name}", v164 / row["source"], measured, 0, True, None, row["measured_elf_sha256"]
    dictionaries = read(approved / "release-bench/results.json")["cases"]
    for name, row in dictionaries.items():
        measured = approved / "release-bench" / name
        yield f"dict-{name}", Path(row["source"]), measured, row["iterations"], True, None, row["elf_sha256"]


def measure(probe, baseline, candidate, n, rss):
    samples, peaks = [], []
    for repeat in range(15):
        pair = (baseline, candidate) if repeat % 2 == 0 else (candidate, baseline)
        if n:
            sample = {str(app): [retain_output_hash(run([app], k)) for k in (0, n)] for app in pair}
            results = list(sample.values())
            assert [(r["status"], r["output_sha256"]) for r in results[0]] == [
                (r["status"], r["output_sha256"]) for r in results[1]
            ]
            samples.append(sample)
        if rss:
            peaks.append({str(app): retain_output_hash(rss_probe(probe, [app], n)) for app in pair})
    result = {"cpu_samples": samples, "rss_samples": peaks}
    if samples:
        def elapsed(sample, app):
            idle, loaded = sample[str(app)]
            assert idle["status"] == loaded["status"] == 0
            return loaded["cpu_ns"] - idle["cpu_ns"]

        times = [(elapsed(sample, candidate), elapsed(sample, baseline)) for sample in samples]
        result["cpu"] = (summarize([a / b for a, b in times], 1.05, False)
                         if min(min(pair) for pair in times) >= 50_000_000
                         else {"verdict": "MEASUREMENT_UNRESOLVED"})
    if peaks:
        assert all(pair[str(candidate)]["output_sha256"] == pair[str(baseline)]["output_sha256"]
                   for pair in peaks)
        result["rss"] = summarize([pair[str(candidate)]["peak_rss_kib"] /
                                   pair[str(baseline)]["peak_rss_kib"] for pair in peaks], 1.10, False)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    root = Path("target").resolve()
    result = {"compiler_sha256": sha(options.compiler), "core": cpu_pin(), "cases": {}}
    for name, source, baseline, n, rss, barrier, expected in baseline_cases(root):
        candidate = folder / name
        baseline_sha = sha(baseline)
        if expected is not None:
            assert expected == baseline_sha, name
        subprocess.run([options.compiler.resolve(), "build", source, "-O2", "-o", candidate],
                       check=True, stdout=subprocess.DEVNULL)
        if barrier:
            subprocess.run(["cc", "-no-pie", f"{candidate}.o", barrier / "allocator-barrier.o",
                            "-Wl,--wrap=malloc", "-o", candidate], check=True)
        candidate_sha = sha(candidate)
        same = baseline_sha == candidate_sha
        row = {"baseline_sha256": baseline_sha, "candidate_sha256": candidate_sha, "identical": same}
        if not same:
            if name.startswith("list-"):
                row["comparison"] = "REMEASUREMENT_REQUIRED"
            else:
                row.update(measure(root / "native-v160/stabilized-bench/peak-rss",
                                   baseline, candidate, n, rss))
        result["cases"][name] = row
        save(folder / "results.json", result)
        print(name, "identical" if same else {key: row[key] for key in ("cpu", "rss", "comparison") if key in row},
              flush=True)


if __name__ == "__main__":
    main()
