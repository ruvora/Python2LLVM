"""Apply the fixed 15-pair release RSS protocol independently of CPU timing."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import rss_probe, save, summarize
from confirm_v169_r12 import ENVIRONMENT, condition, environment_ok
from measure_v166_relative import read, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", required=True, type=int)
    args = parser.parse_args()
    built_path = args.suite / "built.json"
    suite = read(built_path)
    assert len(suite["cases"]) == 28
    assert suite["runner_sha256"] == sha(Path(__file__).with_name("benchmark_record_dict_release.py"))
    probe = Path.cwd() / "target/native-v160/stabilized-bench/peak-rss"
    assert sha(probe) == suite["rss_probe_sha256"]
    os.sched_setaffinity(0, {args.cpu})
    assert condition(args.cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.update(ENVIRONMENT)
    args.output.mkdir()
    protocol = {"suite_sha256": sha(built_path), "compiler_sha256": suite["compiler_sha256"],
                "runner_sha256": sha(Path(__file__)), "probe_sha256": sha(probe), "cpu": args.cpu,
                "cases": list(suite["cases"]), "pairs": 15, "rss_ci_upper_limit": 1.20}
    protocol_path = args.output / "protocol.json"
    save(protocol_path, protocol)
    results = {"protocol_sha256": sha(protocol_path), "cases": {}}
    for name, spec in suite["cases"].items():
        with tempfile.TemporaryDirectory(dir="/measure") as temporary:
            paths = {}
            for arm, digest in spec["elfs"].items():
                path = Path(temporary) / arm
                shutil.copy2(args.suite / name / arm, path)
                assert sha(path) == digest
                paths[arm] = path
            arms = tuple(paths)
            before = condition(args.cpu)
            trials = []
            for pair in range(protocol["pairs"]):
                order = arms[pair % len(arms):] + arms[:pair % len(arms)]
                if pair % 2:
                    order = order[::-1]
                data = {arm: rss_probe(probe, [paths[arm]], spec["input"], timeout=120) for arm in order}
                assert len({item["output"] for item in data.values()}) == 1
                trials.append(data)
            after = condition(args.cpu)
        raw = args.output / f"{name}.json"
        save(raw, trials)
        row = {"raw_sha256": sha(raw), "before": before, "after": after, "rss": {}}
        for arm in ("practical", "same_c_storage"):
            ratios = [trial["native"]["peak_rss_kib"] / trial[arm]["peak_rss_kib"] for trial in trials]
            stats = summarize(ratios, protocol["rss_ci_upper_limit"], False)
            if not environment_ok(before, after, args.cpu):
                stats["verdict"] = "MEASUREMENT_UNRESOLVED"
            row["rss"][arm] = stats
        results["cases"][name] = row
        save(args.output / "results.json", results)
        print(name, row["rss"], flush=True)


if __name__ == "__main__":
    main()
