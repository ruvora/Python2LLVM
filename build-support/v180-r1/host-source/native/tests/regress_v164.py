"""Compare a candidate with the approved V163 scalar, record and string ELFs."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess

from benchmark import cpu_pin, rss_probe, run, save, summarize


def read(path):
    return json.loads(path.read_text())


def retain_output_hash(row):
    output = row.pop("output")
    row["output_sha256"] = hashlib.sha256(output.encode()).hexdigest()
    row["output_bytes"] = len(output.encode())
    return row


def cases(workspace):
    old = workspace / "native-v163/stabilization"
    scalar = workspace / "native-v160/stabilized-bench"
    for name, row in read(old / "baseline/gate.json")["cases"].items():
        yield ("scalar", name, scalar / f"{name}.py", old / f"baseline/{name}-v163",
               {"rust": scalar / f"{name}-rust"}, row["iterations"], "rust_rss_ratio" in row, False)
    obj = old / "objects"
    for name, row in read(obj / "memory-benchmark.json")["cases"].items():
        yield ("record", name, obj / f"{name}.py", obj / f"{name}-pyrustc", {"rust": obj / f"{name}-rust"},
               row["iterations"], True, row["allocates"]["pyrustc"])
    strings = read(old / "final-performance-gate.json")
    for name, row in strings["cases"].items():
        directory = (old / strings["source_files"][name]).parent
        yield ("string", name, directory / f"{name}.py", directory / f"{name}-v163",
               {engine: directory / f"{name}-{engine}" for engine in ("rust-fixed", "rust-utf8")},
               row["iterations"], True, False)
    indexed = old / "scalar-index/indexed"
    row = read(indexed / "results.json")["indexed_lookup"]
    yield ("indexed", "lookup", indexed / "indexed.py", indexed / "indexed-pyrustc",
           {"rust-indexed": indexed / "rust-indexed"}, row["iterations"], True, False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--prior", type=Path, default=Path("target"))
    parser.add_argument("--only", choices=("scalar", "record", "string", "indexed"))
    parser.add_argument("--verify-elf", type=Path,
                        help="verify byte-for-byte equivalence to an earlier measured candidate instead of timing")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    compiler, prior = args.compiler.resolve(), args.prior.resolve()
    probe = prior / "native-v160/stabilized-bench/peak-rss"
    data = dict(compiler_sha256=hashlib.sha256(compiler.read_bytes()).hexdigest(), cpu=cpu_pin(), cases={})
    for group, name, source, previous, native_controls, n, measure_rss, barrier in cases(prior):
        if args.only and group != args.only:
            continue
        app = folder / f"{group}-{name}"
        if args.verify_elf and not (args.verify_elf / app.name).is_file():
            print(app.name, "no measured ELF for equivalence check", flush=True)
            continue
        subprocess.run([compiler, "build", source, "-O2", "-o", app], check=True)
        if barrier:
            subprocess.run(["cc", "-no-pie", f"{app}.o", previous.parent / "allocator-barrier.o",
                            "-Wl,--wrap=malloc", "-o", app], check=True)
        if args.verify_elf:
            measured = args.verify_elf.resolve() / app.name
            actual_hash = hashlib.sha256(app.read_bytes()).hexdigest()
            measured_hash = hashlib.sha256(measured.read_bytes()).hexdigest()
            data["cases"][app.name] = dict(measured_sha256=measured_hash, sha256=actual_hash,
                                           identical=actual_hash == measured_hash)
            save(folder / "results.json", data)
            print(app.name, "same ELF" if actual_hash == measured_hash else "different ELF", flush=True)
            continue
        binaries = {"v164": app, "v163": previous, **native_controls}
        samples, peaks = [], []
        for repeat in range(15):
            order = tuple(binaries) if repeat % 2 == 0 else tuple(reversed(binaries))
            if n:
                row = {key: [retain_output_hash(run([binaries[key]], size)) for size in (0, n)] for key in order}
                for index in (0, 1):
                    distinct = {(value[index]["status"], value[index]["output_sha256"]) for value in row.values()}
                    assert len(distinct) == 1 and distinct.pop()[0] == 0, (name, row)
                samples.append(row)
            if measure_rss:
                row = {key: retain_output_hash(rss_probe(probe, [binaries[key]], n)) for key in order}
                assert len({value["output_sha256"] for value in row.values()}) == 1, (name, row)
                peaks.append(row)
        times = {key: [row[key][1]["cpu_ns"] - row[key][0]["cpu_ns"] for row in samples] for key in binaries} if n else {}
        rss = {key: [row[key]["peak_rss_kib"] for row in peaks] for key in binaries} if peaks else {}
        metrics = {}
        floor = 20_000_000 if group in ("string", "indexed") else 50_000_000
        for key in ("v163", *native_controls):
            if times:
                values = [candidate / control if key == "v163" else control / candidate
                          for candidate, control in zip(times["v164"], times[key])]
                metric = summarize(values, 1.05 if key == "v163" else .90, key != "v163")
                if min(times["v164"] + times[key]) < floor:
                    metric["verdict"] = "MEASUREMENT_UNRESOLVED"
                metrics[f"{key}_cpu"] = metric
            if rss:
                metrics[f"{key}_rss"] = summarize([candidate / control for candidate, control in zip(rss["v164"], rss[key])],
                                                  1.10 if key == "v163" else 1.20, False)
        key = f"{group}-{name}"
        data["cases"][key] = dict(iterations=n, cpu=samples, rss=peaks, metrics=metrics,
                                  cpu_median_ns={k: statistics.median(v) for k, v in times.items()},
                                  rss_median_kib={k: statistics.median(v) for k, v in rss.items()})
        save(folder / "results.json", data)
        print(key, {k: v["verdict"] for k, v in metrics.items()}, flush=True)
    if args.verify_elf and not all(row["identical"] for row in data["cases"].values()):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
