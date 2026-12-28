"""Compare a V180 public-build service with the official V179-r1 ELF."""

from argparse import ArgumentParser
import json
import os
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parent
V179 = ROOT / "target/native-v179/r1"
M = runpy.run_path(str(HERE / "measure-v179-v178-service.py"))
Q = M["Q"]
sha = M["sha"]
PAIR = M["M"]


def load(path):
    return json.loads(path.read_bytes())


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {0, 2} and os.listdir("/sys/class/net") == ["lo"]
    assert "PYRUSTC_HTTP_LOG" not in os.environ
    frozen = V179 / "frozen"
    baseline = frozen / "a7a/app"
    manifest = load(frozen / "freeze.json")
    lock_path = frozen / "evidence/measurement-lock.json"
    assert sha(lock_path) == manifest["artifacts"]["evidence/measurement-lock.json"]
    lock = load(lock_path)
    spec_path = V179 / "relative-service-01/protocol.json"
    spec = load(spec_path)
    assert sha(baseline) == spec["elf"]["candidate"] == manifest["artifacts"]["a7a/app"]
    corpus_path = ROOT / "target/native-v177/r177-s10-exploration.json"
    assert sha(corpus_path) == spec["corpus"]
    corpus = load(corpus_path)
    schedule = spec["order"]
    assert len(schedule) == 30 and schedule.count(["candidate", "approved"]) == 15
    arms = {"approved": baseline, "candidate": args.candidate.resolve(strict=True)}
    identities = {name: sha(path) for name, path in arms.items()}
    args.out.mkdir()
    Q["dump"](args.out / "protocol.json", {"source_protocol": sha(spec_path),
        "elf": identities, "order": schedule, "corpus": spec["corpus"],
        "requests": spec["requests"], "minimum_cpu_ns": spec["minimum_cpu_ns"], "cpus": [0, 2]})
    os.sched_setaffinity(0, {2})
    raw = args.out / "samples.jsonl"
    pairs = []
    with raw.open("x", encoding="utf-8") as stream:
        for index, order in enumerate(schedule, 1):
            pair = {arm: PAIR["measure"](arms[arm], [], args.out / f"{index:02d}-{arm}.log",
                                        corpus, spec["requests"]) for arm in order}
            stream.write(json.dumps(pair, separators=(",", ":")) + "\n")
            stream.flush()
            pairs.append(pair)
            if index % 5 == 0:
                print(f"relative V179 service {index}/30", flush=True)
    assert {name: sha(path) for name, path in arms.items()} == identities
    verdicts = {}
    for metric, key, limit_name in (("cpu", "cpu_ns", "relative_cpu_ratio_upper"),
                                    ("rss", "peak_kib", "relative_rss_ratio_upper")):
        limit = lock["limits"][limit_name]
        eligible = metric != "cpu" or all(row["cpu_ns"] >= spec["minimum_cpu_ns"]
                                          for pair in pairs for row in pair.values())
        interval = PAIR["upper_interval"]([pair["candidate"][key] / pair["approved"][key]
                                           for pair in pairs]) if eligible else None
        verdicts[metric] = {"interval": interval, "limit": limit,
                            "verdict": PAIR["decision"](interval, limit) if eligible else "UNRESOLVED"}
    Q["dump"](args.out / "results.json", {"samples": sha(raw), "gates": verdicts})
    print(json.dumps(verdicts), flush=True)


if __name__ == "__main__":
    main()
