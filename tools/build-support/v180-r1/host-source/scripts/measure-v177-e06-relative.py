"""Measure the relative E06 CPU gate without reusing its absolute exceptions."""
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path.cwd() / "native/tests"))
from benchmark import run, save, summarize
from confirm_v169_r12 import condition, environment_ok
from measure_v166_relative import sha
from measure_v171_record_fields import preamble, staged
from regress_v164 import retain_output_hash

stage = Path("/out")
grouped = "--grouped" in sys.argv[1:]
out = stage / ("r177-s17-e06-relative-grouped" if grouped else "r177-s17-e06-relative")
out.mkdir()
archived, rebuilt = (stage / f"r177-s17-e06-{name}" for name in ("approved", "rebuilt"))
prior_plan = Path("/repo/target/native-v174/e06-s02-measure/protocol.json")
record = json.loads(prior_plan.read_bytes())
assert sha(archived) == sha(rebuilt) == record["executables"]["native"]
cpu = 6
n = record["fixed_input"]
preamble(cpu)
plan = {"metric": "relative CPU against V174 S03", "workload": "E06",
        "cpu": cpu, "input": n, "minimum_net_cpu_ns": 100_000_000,
        "A/A_pairs": 24 if grouped else 10, "A/B_pairs": 30, "upper_limit": 1.05,
        "original_protocol_sha256": sha(prior_plan), "approved_sha256": sha(archived),
        "rebuilt_sha256": sha(rebuilt)}
if grouped:
    original = stage / "r177-s17-e06-relative" / "results.json"
    assert json.loads(original.read_bytes())["relative_verdict"] == "MEASUREMENT_UNRESOLVED"
    plan["preceding_precision_result_sha256"] = sha(original)
    plan["schedule"] = "ABBA or BAAB, alternating; two independent processes per arm"
    plan["A/A_lower_limit"] = 1 / plan["upper_limit"]
    plan["reason"] = "The original A/A showed drift in CPU times across the run; bracket each arm symmetrically and keep the original input."
save(out / "protocol.json", plan)
with staged({"A": (archived, sha(archived)), "B": (rebuilt, sha(rebuilt))}) as arms:
    before = condition(cpu)
    phases = {}
    verdicts = {}
    expected = {}
    for phase, pairs, comparison in (("AA", plan["A/A_pairs"], "A"), ("AB", plan["A/B_pairs"], "B")):
        if phase == "AB" and verdicts["AA"]["verdict"] != "PASS":
            break
        rows = []
        for trial in range(pairs):
            schedule = [("baseline", "A"), ("comparison", comparison)]
            if trial % 2:
                schedule.reverse()
            if grouped:
                schedule += schedule[::-1]
            repeats = {"baseline": [], "comparison": []}
            for offset, (role, arm) in enumerate(schedule):
                small_first = (trial + (offset // 2 if grouped else 0)) % 2 == 0
                samples = {size: run([arms[arm]], size, split_cpu=True)
                           for size in ((0, n) if small_first else (n, 0))}
                for size, item in samples.items():
                    assert item["status"] == 0 and item["output"] == expected.setdefault(size, item["output"])
                repeats[role].append({"net_cpu_ns": samples[n]["cpu_ns"] - samples[0]["cpu_ns"],
                                      "runs": {size: retain_output_hash(s) for size, s in samples.items()}})
            row = {role: ({"net_cpu_ns": sum(item["net_cpu_ns"] for item in measurements),
                           "repeats": measurements} if grouped else measurements[0])
                   for role, measurements in repeats.items()}
            rows.append(row)
        save(out / f"{phase}.json", rows)
        met_floor = min(sample["net_cpu_ns"] for row in rows for arm in row.values()
                        for sample in arm.get("repeats", [arm])) >= plan["minimum_net_cpu_ns"]
        valid = environment_ok(before, condition(cpu), cpu)
        verdicts[phase] = summarize([row["comparison"]["net_cpu_ns"] / row["baseline"]["net_cpu_ns"]
                                     for row in rows], plan["upper_limit"], False)
        if not met_floor or not valid:
            verdicts[phase]["verdict"] = "MEASUREMENT_UNRESOLVED"
        if grouped and phase == "AA" and verdicts[phase]["ci95"][0] < plan["A/A_lower_limit"]:
            verdicts[phase]["verdict"] = "MEASUREMENT_UNRESOLVED"
        phases[phase] = sha(out / f"{phase}.json")
result = {"protocol_sha256": sha(out / "protocol.json"), "samples": phases, "results": verdicts,
          "relative_verdict": verdicts.get("AB", {}).get("verdict", "MEASUREMENT_UNRESOLVED"),
          "absolute_performance_exceptions_retained": 2}
save(out / "results.json", result)
print(json.dumps(result))
