"""Compare short Native-only CPU probes before and after a service change."""

from argparse import ArgumentParser
from pathlib import Path
import runpy
from statistics import median

from catalogs import run_sample
from harness import digest, dump, load, pin_pair, server


def inventory_driver(history):
    legacy = runpy.run_path(str(history / "scripts/pilot-v179-service.py"))
    measure = legacy["measure"]
    wire = load(history / "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json")

    def serve_arm(_arm, _gate, data, log, cpu):
        return server([data["binary"], "--listen", "127.0.0.1:{port}"], log, cpu)

    measure.__globals__["arm_server"] = serve_arm

    def sample(binary, log):
        return measure("native", "APP05", {"initial": 4096, "binary": binary}, wire,
                       (4096, 4, None), log, 4)

    return sample


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--history", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    pin_pair(4, 6)
    args.out.mkdir()
    result = {"scope": "unscored same-host Native-only probe", "requests_per_arm": 4096, "services": {}}
    inventory = inventory_driver(args.history)
    for app in ("a8a", "a8b", "stock-4096"):
        binaries = {arm: folder / app for arm, folder in (("before", args.before), ("after", args.after))}
        identity = {arm: digest(binary) for arm, binary in binaries.items()}
        pairs = []
        for index in range(1, 5):
            pair = {}
            order = ("before", "after") if index in (1, 4) else ("after", "before")
            for arm in order:
                log = args.out / f"{app}-{index}-{arm}.log"
                if app == "stock-4096":
                    sample = inventory(binaries[arm], log)
                    assert sample["stock"] == {"initial": 4096, "final": 2048, "reservations": 2048}, sample
                else:
                    sample = run_sample([binaries[arm], "--listen", "127.0.0.1:{port}"],
                                        app, log, 4, 4096, 4)
                assert sample["valid"] == sample["requests"] and not sample.get("state_error"), sample
                pair[arm] = {key: sample[key] for key in ("cpu_ns", "rss_kib", "requests", "valid")}
            pairs.append(pair)
        assert identity == {arm: digest(binary) for arm, binary in binaries.items()}
        ratio = median(row["after"]["cpu_ns"] / row["before"]["cpu_ns"] for row in pairs)
        result["services"][app] = {"binaries": identity, "pairs": pairs, "cpu_change_fraction": ratio - 1}
        dump(args.out / "probe.json", result)
        print(f"{app}: {100 * (ratio - 1):+.2f}% process CPU, exploratory", flush=True)


if __name__ == "__main__":
    main()
