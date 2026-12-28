"""Record comparable user-space stacks for the frozen V177/V178 order path."""

import argparse
import json
import os
from pathlib import Path
import runpy
import signal
import subprocess
import time


HERE = Path(__file__).resolve().parent
HARNESS = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))


def record(arm, binary, arguments, out, corpus):
    labels = corpus["groups"]["mixed"]
    with HARNESS["server"](binary, arguments, out / f"{arm}.log", cpu=8) as (port, pid):
        for label in labels:
            HARNESS["exchange"](port, label, corpus)
        raw = out / f"{arm}.data"
        with (out / f"{arm}-perf.log").open("wb") as log:
            perf = subprocess.Popen(["perf", "record", "-e", "cpu-clock:u", "-F", "499", "--call-graph",
                                     "dwarf,4096", "-p", str(pid), "-o", raw], stdout=log, stderr=log)
            try:
                time.sleep(.25)
                assert perf.poll() is None, log.name
                for index in range(32768):
                    HARNESS["exchange"](port, labels[index % len(labels)], corpus)
            finally:
                if perf.poll() is None:
                    perf.send_signal(signal.SIGINT)
                perf.wait(timeout=10)
        assert perf.returncode in (0, 130, -signal.SIGINT) and raw.stat().st_size > 0, perf.returncode
    for part, options in (("self", ["--no-children"]), ("inclusive", ["--children", "-g", "none"])):
        with (out / f"{arm}-{part}.txt").open("wb") as report:
            subprocess.run(["perf", "report", "--stdio", *options, "--sort", "symbol",
                            "--percent-limit", "0.25", "-i", raw], stdout=report, check=True)
    return {"elf": HARNESS["hash_file"](binary), "profile": HARNESS["hash_file"](raw)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("approved", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {8, 10} and sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {10})
    corpus = json.loads((HERE.parent / "target/native-v177/r177-s10-exploration.json").read_bytes())
    args.out.mkdir(parents=True)
    result = {arm: record(arm, path.resolve(), ["native"] if arm == "v177" else [], args.out, corpus)
              for arm, path in (("v177", args.approved), ("v178", args.candidate))}
    (args.out / "profiles.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
