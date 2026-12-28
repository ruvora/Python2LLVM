"""Run the historical relative service gate against the approved V180 ELF."""

from argparse import ArgumentParser
import gzip
import json
from pathlib import Path
import runpy

from harness import digest, dump, load, pin_pair


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("stage", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    baseline = args.stage / "v180/pyrustc-v180"
    arm = {"candidate": args.stage / "a7a", "approved": baseline / "bin/a7a"}
    identity = {name: digest(path) for name, path in arm.items()}
    root = Path(__file__).resolve().parents[2]
    approved = load(root / "archive/releases/v1.0.0/RELEASE-BASELINE.json")
    assert identity["approved"] == approved["profiles"]["native-a7a"]
    protocol = args.history / "target/native-v179/r1/relative-service-01/protocol.json"
    spec = load(protocol)
    corpus_path = args.history / "target/native-v177/r177-s10-exploration.json"
    assert digest(corpus_path) == spec["corpus"]
    corpus = load(corpus_path)
    order = spec["order"]
    assert len(order) == 30 and order.count(["candidate", "approved"]) == 15
    server_cpu, client_cpu = spec["cpus"]
    pin_pair(server_cpu, client_cpu)
    inherited = runpy.run_path(str(args.history / "scripts/measure-v178-v177-service.py"))
    args.out.mkdir()
    frozen = {**spec, 'inherited_protocol': digest(protocol), 'elf': identity}
    dump(args.out / "protocol.json", frozen)
    pairs = []
    sample = args.out / "samples.jsonl.gz"
    with gzip.open(sample, "xt", encoding="utf-8") as stream:
        for index, arms in enumerate(order, 1):
            pair = {name: inherited["measure"](arm[name], [], args.out / f"{index:02d}-{name}.log",
                                               corpus, spec["requests"], cpu=server_cpu) for name in arms}
            stream.write(json.dumps(pair) + "\n")
            stream.flush()
            pairs.append(pair)
            print(f"relative-service {index}/30", flush=True)
    assert identity == {name: digest(path) for name, path in arm.items()}
    limits = load(baseline / "evidence/prior/measurement-lock.json")["limits"]
    gates = {}
    for metric, key in (("cpu", "cpu_ns"), ("rss", "peak_kib")):
        cap = limits[f"relative_{metric}_ratio_upper"]
        eligible = metric != "cpu" or all(row[key] >= spec["minimum_cpu_ns"]
                                         for pair in pairs for row in pair.values())
        bounds = inherited["upper_interval"]([pair["candidate"][key] / pair["approved"][key] for pair in pairs]
                                             ) if eligible else None
        gates[metric] = {"interval": bounds, "limit": cap,
                         "verdict": inherited["decision"](bounds, cap) if bounds else "UNRESOLVED"}
    dump(args.out / "results.json", {"gates": gates, "samples": digest(sample)})
    print(json.dumps(gates), flush=True)


if __name__ == "__main__":
    main()
