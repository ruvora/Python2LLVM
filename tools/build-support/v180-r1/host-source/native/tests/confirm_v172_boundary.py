"""Resolve one ambiguous V172 CPU comparison with a longer, separate protocol."""

import argparse
import json
import math
from pathlib import Path

from confirm_v169_r12 import condition
from confirm_v172_new import bindings
from measure_v171_record_fields import new_cpu, preamble, read, rss_pairs, save, sha, staged, summarize_new


def confirm(candidate, build, initial, output, case, cpu):
    manifest = read(build / "built.json")
    assert manifest["compiler_sha256"] == sha(candidate)
    prior_plan = read(initial / "protocol.json")
    prior_report = read(initial / "results.json")
    prior = prior_report["cases"][case]
    original = prior_plan["cases"][case]
    assert prior_plan["compiler_sha256"] == sha(candidate)
    assert prior_report["protocol_sha256"] == sha(initial / "protocol.json")
    assert original["elfs"] == manifest["cases"][case]["elfs"]
    assert any(result["verdict"] == "MEASUREMENT_UNRESOLVED" for result in prior["cpu"].values())
    raw = initial / case / "cpu.jsonl"
    assert sha(raw) == prior["cpu_sha256"]
    least = min(min(json.loads(line)["net_cpu_ns"].values()) for line in raw.read_text().splitlines())
    assert least >= prior_plan["floor_ns_per_arm"] and prior["environment_ok"]

    floor, target = 1_000_000_000, 1_200_000_000
    groups = 12 * math.ceil(target * original["groups"] / least / 12)
    spec = {"input": original["input"], "elfs": original["elfs"], "groups": groups}
    probe = Path(prior_plan["probe"])
    assert sha(probe) == prior_plan["probe_sha256"]
    preamble(cpu)
    output.mkdir(parents=True)
    prior_bytes = (initial / "results.json").read_bytes()
    (output / "prior-results.json").write_bytes(prior_bytes)
    plan = {"classification": "V172-r1 separate measurement-resolution check",
            "compiler_sha256": sha(candidate), "build_sha256": sha(build / "built.json"),
            "runner_sha256": sha(Path(__file__)), "prior_protocol_sha256": sha(initial / "protocol.json"),
            "prior_results_sha256": sha(output / "prior-results.json"), "prior_cpu_sha256": sha(raw),
            "cpu": cpu, "pairs_per_phase": 30, "rss_pairs": 15, "floor_ns_per_arm": floor,
            "target_ns_per_arm": target, "probe": str(probe), "probe_sha256": sha(probe), "cases": {case: spec}}
    save(output / "protocol.json", plan)
    folder = output / case
    folder.mkdir()
    with staged(bindings(build, case, spec)) as arms:
        before = condition(cpu)
        times = new_cpu(arms, spec, plan, folder / "cpu.jsonl")
        peaks = rss_pairs(arms, probe, spec["input"], plan["rss_pairs"])
        after = condition(cpu)
    save(folder / "rss.json", peaks)
    result = summarize_new(times, peaks, plan, spec, before, after)
    result.update(before=before, after=after,
                  cpu_sha256=sha(folder / "cpu.jsonl"), rss_sha256=sha(folder / "rss.json"))
    save(output / "results.json", {"protocol_sha256": sha(output / "protocol.json"), "cases": {case: result}})
    print(case, result["cpu"], result["rss"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("build", type=Path)
    parser.add_argument("initial", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("case")
    parser.add_argument("--cpu", type=int, default=4)
    args = parser.parse_args()
    confirm(args.candidate, args.build, args.initial, args.output, args.case, args.cpu)
