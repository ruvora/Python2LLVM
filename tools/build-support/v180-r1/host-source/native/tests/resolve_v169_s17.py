"""Run one enlarged, pre-frozen A/A and A/B confirmation of the four equal ELF cases."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

from benchmark import save
from confirm_v169_r12 import ENVIRONMENT, PAIRS, condition, multiple, phase
from measure_v166_relative import read, sha


TARGET_NS = 1_400_000_000
FLOOR_NS = 1_000_000_000


def cpu_pair(cpu):
    description = Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list").read_text().strip()
    siblings = set()
    for segment in description.split(","):
        first, _, last = segment.partition("-")
        siblings.update(range(int(first), int(last or first) + 1))
    return siblings


def freeze(root, output, cpu, image):
    prior = root / "target/native-v169/confirmation-r12"
    protocol, results = read(prior / "protocol.json"), read(prior / "results.json")
    assert results["protocol_sha256"] == sha(prior / "protocol.json")
    cases = {}
    for name, row in results["cases"].items():
        if row.get("verdict") != "MEASUREMENT_UNRESOLVED":
            continue
        spec = protocol["cases"][name]
        assert sha(prior / "executions" / name / "aa.jsonl") == row["aa"]["sha256"]
        shortest = row["aa"]["minimum_net_ns"]
        assert shortest > 0
        assert spec["elfs"]["baseline"]["sha256"] == spec["elfs"]["candidate"]["sha256"]
        cases[name] = {**spec, "prior_minimum_net_ns": shortest, "prior_groups": spec["groups"],
                       "groups": multiple(TARGET_NS * spec["groups"] / shortest, 4)}
        for binding in spec["elfs"].values():
            assert sha(root / binding["path"]) == binding["sha256"]
    assert set(cases) == {"final-primary/short-keys", "v168/long-cross", "v168/shared-retained", "v168/cross-view"}
    output.mkdir(parents=True, exist_ok=False)
    save(output / "protocol.json", {"cases": cases, "cpu": cpu, "container_cpu_pair": sorted(cpu_pair(cpu)),
                                    "pairs_per_phase": PAIRS, "target_ns_per_arm": TARGET_NS,
                                    "floor_ns_per_arm": FLOOR_NS, "aa_floor": 1 / 1.05,
                                    "regression_ceiling": 1.05, "network": "none", "container_image": image,
                                    "environment": ENVIRONMENT, "prior_protocol_sha256": sha(prior / "protocol.json"),
                                    "prior_results_sha256": sha(prior / "results.json"),
                                    "script_sha256": sha(Path(__file__)),
                                    "phase_helper_sha256": sha(Path(__file__).with_name("confirm_v169_r12.py")),
                                    "runner_sha256": sha(Path(__file__).with_name("benchmark.py"))})
    print({name: spec["groups"] for name, spec in cases.items()}, flush=True)


def measure(root, output):
    plan = read(output / "protocol.json")
    assert sha(Path(__file__)) == plan["script_sha256"]
    for key, name in (("phase_helper_sha256", "confirm_v169_r12.py"), ("runner_sha256", "benchmark.py")):
        assert sha(Path(__file__).with_name(name)) == plan[key]
    assert not (output / "executions").exists()
    cpu = plan["cpu"]
    assert sorted(os.sched_getaffinity(0)) == plan["container_cpu_pair"] == sorted(cpu_pair(cpu))
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max" and Path("/measure").is_mount()
    os.environ.clear()
    os.environ.update(ENVIRONMENT)
    results = {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for name, spec in plan["cases"].items():
        dest = output / "executions" / name
        dest.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(dir="/measure") as scratch:
            paths = {arm: Path(scratch) / arm for arm in spec["elfs"]}
            for arm, binding in spec["elfs"].items():
                shutil.copy2(root / binding["path"], paths[arm])
                paths[arm].chmod(0o555)
                assert sha(paths[arm]) == binding["sha256"]
            aa = phase({arm: paths["baseline"] for arm in paths}, spec, plan, dest / "aa.jsonl", "aa")
            row = {"aa": aa, "verdict": "MEASUREMENT_UNRESOLVED"}
            if aa["cpu"]["candidate"]["verdict"] == "PASS":
                ab = phase(paths, spec, plan, dest / "ab.jsonl", "ab")
                row.update(ab=ab, verdict=ab["cpu"]["candidate"]["verdict"])
            assert all(sha(paths[arm]) == binding["sha256"] for arm, binding in spec["elfs"].items())
        results["cases"][name] = row
        save(output / "results.json", results)
        print(name, aa["cpu"]["candidate"], aa["minimum_net_ns"], row.get("ab", {}).get("cpu"), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("freeze", "measure"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int)
    parser.add_argument("--image")
    args = parser.parse_args()
    if args.phase == "freeze":
        assert args.cpu is not None and args.image
        freeze(Path.cwd(), args.output, args.cpu, args.image)
    else:
        measure(Path.cwd(), args.output)
