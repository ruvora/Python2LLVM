"""Rebuild the 16 approved V169 inputs and remeasure any ELF that changed."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from statistics import median

from benchmark import rss_probe, save, summarize
from confirm_v169_r12 import ENVIRONMENT, FLOOR_NS, PAIRS, condition, multiple, phase
from measure_v166_relative import read, sha


def build(root, output, compiler, cpu, image):
    target = root / "target/native-v169"
    stabilization = target / "stabilization"
    original = stabilization / "new-r12"
    old_plan, old_results = read(original / "protocol.json"), read(original / "results.json")
    assert sha(original / "protocol.json") == old_results["protocol_sha256"]
    probe = root / "target/native-v160/stabilized-bench/peak-rss"
    assert sha(probe) == old_plan["rss_probe_sha256"]
    output.mkdir(parents=True, exist_ok=False)
    cases = {}
    for name in (*old_plan["cases"], "borrowed", "owned", "shared"):
        pilot = name in ("borrowed", "owned", "shared")
        if pilot:
            # The independently reviewed four-execution evidence includes the
            # approved supplementary borrowed result for the same r12 ELF.
            folder = stabilization / "pilot-r13"
            prefix = f"{name}-"
            source = target / "pilot-r2" / f"{name}.py"
            prior_plan = read(folder / f"{name}-protocol.json")
            prior = read(folder / f"{name}-result.json")
            previous_raw = folder / f"{name}-samples.json"
            assert sha(folder / f"{name}-protocol.json") == prior["protocol_sha256"]
            count = prior_plan["count"]
        else:
            folder = original / name
            prefix = ""
            source = target / "full/new-r3" / name / "source.py"
            prior_plan = old_plan["cases"][name]
            prior = old_results["cases"][name]
            previous_raw = folder / "samples.json"
            count = prior_plan["input"]
            assert sha(source) == prior_plan["source_sha256"]
        assert sha(previous_raw) == prior["samples_sha256"]
        build_dir = output / name
        build_dir.mkdir()
        metadata = {"source": str(source), "source_sha256": sha(source), "input": count, "elfs": {},
                    "prior_elfs": prior_plan["elfs"], "prior_samples_sha256": sha(previous_raw),
                    "prior_samples_path": str(previous_raw.relative_to(root))}
        shutil.copy2(source, build_dir / "source.py")
        trace = build_dir / "execve"
        subprocess.run(["strace", "-qq", "-f", "-e", "trace=execve", "-s", "1024", "-o", trace,
                        compiler, "build", source, "-O2", "-o", build_dir / "native"],
                       env={**os.environ, "PATH": "/usr/bin:/bin"}, check=True)
        app_meta = read(build_dir / "native.json")
        segments = subprocess.check_output(["readelf", "-lW", build_dir / "native"], text=True)
        symbols = subprocess.check_output(["nm", build_dir / "native"], text=True)
        (build_dir / "segments.txt").write_text(segments)
        (build_dir / "symbols.txt").write_text(symbols)
        assert '/rustc"' not in trace.read_text() and '/cargo"' not in trace.read_text()
        assert not app_meta["runtime_services"] and app_meta["bridge_archive"] is None
        assert "pyr_v1_" not in symbols and not any(line.lstrip().startswith("TLS") for line in segments.splitlines())
        metadata["linkage"] = {"trace_sha256": sha(trace), "rustc_cargo": 0, "runtime_services": [], "tls_bytes": 0}
        for arm, digest in prior_plan["elfs"].items():
            assert sha(folder / (prefix + arm)) == digest
            target_path = build_dir / arm
            if arm != "native":
                shutil.copy2(folder / (prefix + arm), target_path)
            metadata["elfs"][arm] = sha(target_path)
        metadata["identical"] = metadata["elfs"] == prior_plan["elfs"]
        if metadata["identical"]:
            assert all(value["verdict"] == "PASS" for kind in ("cpu", "rss") for value in prior[kind].values())
            shutil.copy2(previous_raw, build_dir / "reused-samples.json")
            save(build_dir / "reused.json", {key: prior[key] for key in ("cpu", "rss", "samples_sha256")})
        else:
            raw = read(previous_raw)["cpu"]
            groups = [group for row in raw for group in (row if isinstance(row, list) else [row])]
            estimates = {arm: median(group[arm][str(count)]["cpu_ns"] - group[arm]["0"]["cpu_ns"] for group in groups)
                         for arm in prior_plan["elfs"]}
            metadata["groups"] = multiple(925_000_000 / min(estimates.values()), 12)
            metadata["prior_ns_per_invocation"] = estimates
        cases[name] = metadata
    save(output / "protocol.json", {"compiler_sha256": sha(compiler), "cases": cases, "cpu": cpu,
                                    "container_image": image, "pairs_per_phase": PAIRS, "floor_ns_per_arm": FLOOR_NS,
                                    "target_ns_per_arm": 925_000_000, "rss_pairs": 15,
                                    "rss_probe": str(probe.relative_to(root)), "rss_probe_sha256": sha(probe),
                                    "script_sha256": sha(Path(__file__)), "environment": ENVIRONMENT,
                                    "phase_helper_sha256": sha(Path(__file__).with_name("confirm_v169_r12.py")),
                                    "runner_sha256": sha(Path(__file__).with_name("benchmark.py"))})
    print({name: spec.get("groups", "exact ELF reuse") for name, spec in cases.items()}, flush=True)


def measure(root, output):
    protocol = read(output / "protocol.json")
    for key, path in (("script_sha256", Path(__file__)), ("phase_helper_sha256", Path(__file__).with_name("confirm_v169_r12.py")),
                      ("runner_sha256", Path(__file__).with_name("benchmark.py"))):
        assert sha(path) == protocol[key]
    assert not (output / "results.json").exists()
    os.sched_setaffinity(0, {protocol["cpu"]})
    assert condition(protocol["cpu"])["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.clear()
    os.environ.update(ENVIRONMENT)
    probe = root / protocol["rss_probe"]
    assert sha(probe) == protocol["rss_probe_sha256"]
    results = {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for name, spec in protocol["cases"].items():
        folder = output / name
        assert all(sha(folder / arm) == digest for arm, digest in spec["elfs"].items())
        if spec["identical"]:
            row = read(folder / "reused.json")
            assert sha(folder / "reused-samples.json") == row["samples_sha256"]
            row["reused"] = True
        else:
            with tempfile.TemporaryDirectory(dir="/measure") as scratch:
                apps = {arm: Path(scratch) / arm for arm in spec["elfs"]}
                for arm, app in apps.items():
                    shutil.copy2(folder / arm, app)
                    app.chmod(0o555)
                    assert sha(app) == spec["elfs"][arm]
                receipt = phase(apps, spec, protocol, folder / "cpu.jsonl", "pop")
                peaks = []
                arms = list(apps)
                for pair in range(protocol["rss_pairs"]):
                    peak = {arm: rss_probe(probe, [apps[arm]], spec["input"])
                            for arm in (arms if pair % 2 == 0 else arms[::-1])}
                    assert len({row["output"] for row in peak.values()}) == 1
                    peaks.append(peak)
                assert all(sha(app) == spec["elfs"][arm] for arm, app in apps.items())
            save(folder / "rss-samples.json", peaks)
            row = {"cpu": receipt["cpu"], "cpu_receipt": receipt,
                   "rss": {arm: summarize([peak["native"]["peak_rss_kib"] / peak[arm]["peak_rss_kib"]
                                          for peak in peaks], 1.2, False) for arm in arms[1:]},
                   "rss_samples_sha256": sha(folder / "rss-samples.json"), "reused": False}
        results["cases"][name] = row
        save(output / "results.json", results)
        print(name, "exact ELF reuse" if row["reused"] else (row["cpu"], row["rss"]), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("build", "measure"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--cpu", type=int, default=9)
    parser.add_argument("--image")
    args = parser.parse_args()
    if args.phase == "build":
        assert args.compiler and args.image
        build(Path.cwd(), args.output, args.compiler, args.cpu, args.image)
    else:
        measure(Path.cwd(), args.output)
