"""Freeze and run the V169 r12 confirmation without building any benchmark ELF."""
import argparse
import itertools
from json import dumps
import math
import os
from pathlib import Path
import shutil
from statistics import median
import tempfile
import time

from benchmark import run, save, summarize
from measure_v166_relative import read, sha
from regress_v164 import retain_output_hash


COMPILER_SHA = "7ad42760f43fd8dd1fa15382e98519a1dadc4512d4705c4c45b8585766fbdf40"
PAIRS = 30
TARGET_NS = 750_000_000
FLOOR_NS = 500_000_000
ENVIRONMENT = {"LC_ALL": "C", "TZ": "UTC", "PATH": "/usr/bin:/bin", "TMPDIR": "/measure"}


def multiple(value, quantum):
    return math.ceil(value / quantum) * quantum


def source_binding(root, record):
    baseline = Path(record["baseline"])
    if not baseline.exists():
        _, relative = str(baseline).split("/evidence/", 1)
        baseline = (root / relative).resolve()
        assert baseline.is_relative_to(root)
    binding = {
        "baseline": (baseline, record["approved_sha256"]),
        "candidate": (Path(record["candidate"]), record["candidate_sha256"]),
    }
    assert binding["baseline"][1] == binding["candidate"][1]
    return {name: {"path": str(path.relative_to(root) if path.is_relative_to(root) else path), "sha256": digest}
            for name, (path, digest) in binding.items()}


def freeze(root, output, cpu, image):
    base = root / "target/native-v169"
    evidence = base / "stabilization"
    compiler = base / "pyrustc-native-r12"
    pop = evidence / "new-r12"
    pop_plan, pop_results = read(pop / "protocol.json"), read(pop / "results.json")
    assert sha(compiler) == pop_plan["compiler_sha256"] == COMPILER_SHA
    assert sha(pop / "protocol.json") == pop_results["protocol_sha256"]
    n = pop_plan["cases"]["pop_last"]["input"]
    pop_elves = pop_plan["cases"]["pop_last"]["elfs"]
    pop_raw = pop / "pop_last/samples.json"
    assert sha(pop_raw) == pop_results["cases"]["pop_last"]["samples_sha256"]
    pop_samples = read(pop_raw)["cpu"]
    costs = {arm: median(item[arm][str(n)]["cpu_ns"] - item[arm]["0"]["cpu_ns"]
                         for pair in pop_samples for item in pair) for arm in pop_elves}
    cases = {"pop_last": {"input": n, "groups": multiple(TARGET_NS / min(costs.values()), 12),
                          "prior_ns_per_invocation": costs,
                          "elfs": {arm: {"path": str((pop / "pop_last" / arm).relative_to(root)), "sha256": digest}
                                   for arm, digest in pop_elves.items()}}}

    previous = evidence / "v168-resolution-r10"
    previous_protocol, previous_results = read(previous / "protocol.json"), read(previous / "results.json")
    assert sha(previous / "protocol.json") == previous_results["protocol_sha256"]
    audit_file = evidence / "elf-audit-r12/elf-audit.json"
    audit = read(audit_file)
    assert audit["compiler_sha256"] == COMPILER_SHA and len(audit["cases"]) == 107
    assert all(row["identical"] for row in audit["cases"].values())
    labels = {row["candidate_sha256"]: row for row in audit["cases"].values()}
    previous_raw = {}
    for name, result in previous_results["cases"].items():
        if result["cpu"]["verdict"] != "MEASUREMENT_UNRESOLVED":
            continue
        spec = previous_protocol["cases"][name]
        record = labels[spec["elf"]["candidate_sha256"]]
        assert record["approved_sha256"] == spec["elf"]["approved_sha256"]
        aa = previous / name / "aa.json"
        assert sha(aa) == result["aa_sha256"]
        estimate = median(pair["net_cpu_ns"]["a"] / spec["groups"] for pair in read(aa)["pairs"])
        assert estimate > 0
        cases[name] = {"input": spec["input"], "groups": multiple(max(spec["groups"], TARGET_NS / estimate), 4),
                       "prior_ns_per_invocation": estimate, "elfs": source_binding(root, record)}
        previous_raw[name] = sha(aa)
    assert len(cases) == 12
    for spec in cases.values():
        for binding in spec["elfs"].values():
            assert sha(root / binding["path"]) == binding["sha256"]

    output.mkdir(parents=True, exist_ok=False)
    save(output / "protocol.json", {
        "candidate": "r12", "compiler_sha256": COMPILER_SHA, "cpu": cpu,
        "container_image": image, "network": "none", "target_ns_per_arm": TARGET_NS,
        "floor_ns_per_arm": FLOOR_NS, "pairs_per_phase": PAIRS, "cpu_metric": "wait4 user + system net of input 0",
        "pop_cpu_floor": .90, "regression_ceiling": 1.05, "aa_floor": 1 / 1.05,
        "order": "all arm permutations in lexicographic order, full-first and zero-first, rotated by pair index",
        "local_staging": "Linux executable tmpfs with pre- and post-measurement SHA-256; A/A uses one executable",
        "environment": ENVIRONMENT, "environment_gate": "singleton affinity, unchanged max quota and zero new throttling",
        "pop_prior_protocol_sha256": sha(pop / "protocol.json"), "pop_prior_samples_sha256": sha(pop_raw),
        "relative_prior_protocol_sha256": sha(previous / "protocol.json"),
        "relative_prior_results_sha256": sha(previous / "results.json"),
        "relative_prior_aa_sha256": previous_raw, "audit_sha256": sha(audit_file),
        "script_sha256": sha(Path(__file__)), "runner_sha256": sha(Path(__file__).with_name("benchmark.py")),
        "cases": cases,
    })
    print(f"Frozen {len(cases)} cases and {PAIRS} pairs per phase", flush=True)


def condition(cpu):
    def read_if_present(path):
        path = Path(path)
        return path.read_text().strip() if path.exists() else None

    base = Path(f"/sys/devices/system/cpu/cpu{cpu}")
    siblings = read_if_present(base / "topology/thread_siblings_list")
    cpus = {cpu}
    for segment in (siblings or str(cpu)).split(","):
        first, _, last = segment.partition("-")
        cpus.update(range(int(first), int(last or first) + 1))
    return {
        "utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "affinity": sorted(os.sched_getaffinity(0)),
        "cpus_effective": read_if_present("/sys/fs/cgroup/cpuset.cpus.effective"),
        "cpu_max": read_if_present("/sys/fs/cgroup/cpu.max"),
        "cpu_stat": read_if_present("/sys/fs/cgroup/cpu.stat"),
        "cpu_pressure": read_if_present("/proc/pressure/cpu"), "loadavg": read_if_present("/proc/loadavg"),
        "proc_stat_cpus": [line for line in Path("/proc/stat").read_text().splitlines()
                           if line.partition(" ")[0] in {f"cpu{i}" for i in cpus}],
        "thread_siblings_list": siblings, "kernel": os.uname().release,
    }


def environment_ok(before, after, cpu):
    def stat(row):
        return {key: int(value) for key, value in (line.split() for line in row["cpu_stat"].splitlines())}

    return (before["affinity"] == after["affinity"] == [cpu]
            and before["cpu_max"] == after["cpu_max"] and before["cpu_max"].split()[0] == "max"
            and stat(before)["nr_throttled"] == stat(after)["nr_throttled"])


def paired(paths, input_count, groups, pair_count, cpu, output):
    arms = tuple(paths)
    orders = [(order, counts) for order in itertools.permutations(arms)
              for counts in ((0, input_count), (input_count, 0))]
    assert groups % len(orders) == 0
    before = condition(cpu)
    expected = {}
    totals_by_pair = []
    with output.open("x", encoding="utf-8") as stream:
        for pair in range(pair_count):
            runs = []
            totals = dict.fromkeys(arms, 0)
            for group in range(groups):
                order, counts = orders[(pair + group) % len(orders)]
                for arm in order:
                    measured = {}
                    for n in counts:
                        trial = retain_output_hash(run([paths[arm]], n, split_cpu=True))
                        assert trial["status"] == 0, trial
                        assert expected.setdefault(n, trial["output_sha256"]) == trial["output_sha256"]
                        runs.append({"arm": arm, "input": n, **trial})
                        measured[n] = trial["cpu_ns"]
                    totals[arm] += measured[input_count] - measured[0]
            stream.write(dumps({"pair": pair, "net_cpu_ns": totals, "runs": runs}, separators=(",", ":")) + "\n")
            stream.flush()
            totals_by_pair.append(totals)
    after = condition(cpu)
    return totals_by_pair, {"sha256": sha(output), "before": before, "after": after,
                            "environment_ok": environment_ok(before, after, cpu),
                            "minimum_net_ns": min(min(pair.values()) for pair in totals_by_pair)}


def phase(paths, spec, protocol, output, kind):
    totals, result = paired(paths, spec["input"], spec["groups"], protocol["pairs_per_phase"], protocol["cpu"], output)
    pop = kind == "pop"
    reference = "native" if pop else "baseline"
    targets = ("practical", "same_c_storage") if pop else ("candidate",)
    result["cpu"] = {}
    for target in targets:
        metric = (summarize([pair[target] / pair[reference] for pair in totals], .90 if pop else 1.05, pop)
                  if result["minimum_net_ns"] > 0 else {"verdict": "MEASUREMENT_UNRESOLVED"})
        if (not result["environment_ok"] or result["minimum_net_ns"] < protocol["floor_ns_per_arm"]
                or kind == "aa" and metric.get("ci95", [0])[0] < protocol["aa_floor"]):
            metric["verdict"] = "MEASUREMENT_UNRESOLVED"
        result["cpu"][target] = metric
    return result


def measure(root, output):
    protocol = read(output / "protocol.json")
    assert protocol["script_sha256"] == sha(Path(__file__))
    assert protocol["runner_sha256"] == sha(Path(__file__).with_name("benchmark.py"))
    assert protocol["compiler_sha256"] == sha(root / "target/native-v169/pyrustc-native-r12")
    assert not (output / "results.json").exists() and not (output / "executions").exists()
    cpu = protocol["cpu"]
    assert os.sched_getaffinity(0) == {cpu} and condition(cpu)["cpu_max"].split()[0] == "max"
    assert Path("/measure").is_mount()
    os.environ.clear()
    os.environ.update(ENVIRONMENT)
    results = {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for name, spec in protocol["cases"].items():
        dest = output / "executions" / name
        dest.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(dir="/measure") as scratch:
            paths = {arm: Path(scratch) / arm for arm in spec["elfs"]}
            for arm, binding in spec["elfs"].items():
                shutil.copy2(root / binding["path"], paths[arm])
                paths[arm].chmod(0o555)
                assert sha(paths[arm]) == binding["sha256"]
            if name == "pop_last":
                row = {"pop": phase(paths, spec, protocol, dest / "pop.jsonl", "pop")}
            else:
                aa = phase({arm: paths["baseline"] for arm in paths}, spec, protocol, dest / "aa.jsonl", "aa")
                row = {"aa": aa, "verdict": "MEASUREMENT_UNRESOLVED"}
                if aa["cpu"]["candidate"]["verdict"] == "PASS":
                    ab = phase(paths, spec, protocol, dest / "ab.jsonl", "ab")
                    row.update(ab=ab, verdict=ab["cpu"]["candidate"]["verdict"])
            assert all(sha(paths[arm]) == binding["sha256"] for arm, binding in spec["elfs"].items())
        results["cases"][name] = row
        save(output / "results.json", results)
        print(name, row["pop"]["cpu"] if name == "pop_last" else (row["aa"]["cpu"], row.get("ab", {}).get("cpu")), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("freeze", "measure"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int)
    parser.add_argument("--image")
    args = parser.parse_args()
    root = Path.cwd()
    if args.phase == "freeze":
        assert args.cpu is not None and args.image
        freeze(root, args.output, args.cpu, args.image)
    else:
        measure(root, args.output)


if __name__ == "__main__":
    main()
