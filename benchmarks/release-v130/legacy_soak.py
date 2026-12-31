"""Replay the approved APP09 mixed corpus for 30 minutes against the Legacy ELF."""

from argparse import ArgumentParser
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import runpy
import time

from harness import digest, dump, load, pin_pair, server
from soak import resources


def run(history, binary, out, sha256):
    assert digest(binary) == sha256
    out.mkdir()
    pin_pair(4, 6)
    pilot = runpy.run_path(str(history / "scripts/pilot-v179-service.py"))
    wire_path = history / "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
    root = Path(__file__).resolve().parents[2]
    prior = load(root / "docs/benchmarks/evidence/v1.1.0/cpu-followup-scoring-lock.json")
    assert digest(wire_path) == prior["app_reference_wire_sha256"]
    cases, oracle = pilot["workload"]("APP09", load(wire_path))
    rate, duration = 512, 1800
    count = rate * duration
    samples = []
    outcomes = Counter()
    first_errors = []
    with server([binary, "--listen", "127.0.0.1:{port}"], out / "server.log", 4) as (port, pid):
        idle = resources(pid)
        start = time.perf_counter_ns()

        def send(index):
            due = start + index * 1_000_000_000 // rate
            delay = due - time.perf_counter_ns()
            if delay > 0:
                time.sleep(delay / 1e9)
            slot = index % len(cases)
            try:
                response, _, _ = pilot["status_and_body"](port, cases[slot], due)
                if pilot["comparable"](response, cases[slot], oracle[slot]):
                    return str(response["status"]), None
                return "unexpected", {"index": index, "response": response}
            except (OSError, ValueError) as error:
                return "unexpected", {"index": index, "error": str(error)}

        with ThreadPoolExecutor(max_workers=8) as pool:
            for begin in range(0, count, rate):
                for status, error in pool.map(send, range(begin, begin + rate)):
                    outcomes[status] += 1
                    if error and len(first_errors) < 20:
                        first_errors.append(error)
                if (begin // rate + 1) % 15 == 0:
                    samples.append({"seconds": (time.perf_counter_ns() - start) / 1e9, **resources(pid)})
        elapsed = (time.perf_counter_ns() - start) / 1e9
        deadline = time.monotonic() + 5
        drained = resources(pid)
        while drained["fd"] != idle["fd"] and time.monotonic() < deadline:
            time.sleep(.05)
            drained = resources(pid)
    result = {"app": "a7a", "workload": "APP09", "binary": sha256, "duration_s": elapsed,
              "rate": rate, "requests": count, "outcomes": outcomes, "errors": first_errors,
              "idle": idle, "drained": drained, "resource_samples": samples}
    dump(out / "result.json", result)
    print(f"Legacy APP09: {count} requests, {outcomes['unexpected']} unexpected responses", flush=True)
    assert sum(outcomes.values()) == count and not first_errors and idle["fd"] == drained["fd"], result


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("sha256")
    args = parser.parse_args()
    run(args.history, args.binary, args.out, args.sha256)
