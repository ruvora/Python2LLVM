"""Compare the frozen V179 service with S09 on the inherited service workload."""

from argparse import ArgumentParser
import json
import os
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
M = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))
Q = runpy.run_path(str(HERE / "qualify-v179-a1.py"))
sha = M["hash_file"]


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("frozen", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    assert sorted(os.listdir("/sys/class/net")) == ["lo"] and os.sched_getaffinity(0) == {0, 2}
    os.sched_setaffinity(0, {2})
    freeze = json.loads((args.frozen / "freeze.json").read_bytes())
    lock = json.loads((args.frozen / "evidence/measurement-lock.json").read_bytes())
    approved = ROOT / "target/native-v178/r178-release/pyrustc-v178"
    approved_protocol = approved / "evidence/v178/s09-service/protocol.json"
    spec = json.loads(approved_protocol.read_bytes())
    corpus_path = ROOT / "target/native-v177/r177-s10-exploration.json"
    assert sha(corpus_path) == spec["corpus"]
    corpus = json.loads(corpus_path.read_bytes())
    assert corpus["groups"]["mixed"] == spec["groups"]
    arms = {"approved": approved / "bin/a7a", "candidate": (args.frozen / "a7a/app").resolve()}
    assert sha(arms["approved"]) == spec["elf"]["v178"] == lock["inputs"]["elf"]["native"]["a7a"]
    assert sha(arms["candidate"]) == freeze["artifacts"]["a7a/app"]
    order = [("candidate", "approved") if item == "native_first" else ("approved", "candidate")
             for item in lock["timing"]["order"]]
    assert len(order) == 30 and order.count(("candidate", "approved")) == 15
    args.out.mkdir()
    protocol_path = args.out / "protocol.json"
    Q["dump"](protocol_path, {"approved_protocol": sha(approved_protocol), "corpus": spec["corpus"],
                              "elf": {name: sha(path) for name, path in arms.items()},
                              "order": order, "requests": spec["requests"], "cpus": [0, 2],
                              "minimum_cpu_ns": spec["minimum_cpu_ns"], "kernel": os.uname().release})
    raw = args.out / "samples.jsonl"
    pairs = []
    with raw.open("x", encoding="utf-8") as stream:
        for index, pair_order in enumerate(order, 1):
            pair = {arm: M["measure"](arms[arm], [], args.out / f"{index:02d}-{arm}.log", corpus, spec["requests"])
                    for arm in pair_order}
            stream.write(json.dumps(pair, separators=(",", ":")) + "\n")
            stream.flush()
            pairs.append(pair)
            if index % 5 == 0:
                print(f"relative service {index}/30", flush=True)
    verdicts = {}
    for metric, key, limit_name in (("cpu", "cpu_ns", "relative_cpu_ratio_upper"),
                                    ("rss", "peak_kib", "relative_rss_ratio_upper")):
        limit = lock["limits"][limit_name]
        interval = M["upper_interval"]([pair["candidate"][key] / pair["approved"][key] for pair in pairs])
        eligible = metric != "cpu" or all(row["cpu_ns"] >= spec["minimum_cpu_ns"]
                                          for pair in pairs for row in pair.values())
        verdicts[metric] = {"interval": interval if eligible else None, "limit": limit,
                            "verdict": M["decision"](interval, limit) if eligible else "UNRESOLVED"}
    Q["dump"](args.out / "results.json", {"protocol": sha(protocol_path), "samples": sha(raw), "gates": verdicts})
    print(json.dumps(verdicts), flush=True)


if __name__ == "__main__":
    main()
