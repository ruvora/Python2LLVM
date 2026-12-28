"""Run the approved APP09 soak against the public V180 service ELF."""

from argparse import ArgumentParser
from collections import Counter, deque
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import runpy
import time


V179 = runpy.run_path(str(Path(__file__).resolve().parents[1] / "soak-v179-app09.py"))
P = V179["P"]
Q = V179["Q"]


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("qualification", type=Path)
    parser.add_argument("measurement_lock", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    wire_path = args.qualification / "cpython-wire.json"
    corpus_path = args.qualification / "corpus.json"
    receipt = json.loads((args.qualification / "qualification.json").read_bytes())
    assert Q["sha"](wire_path) == receipt["wire"]["cpython"]
    assert Q["sha"](corpus_path) == receipt["corpus"]
    lock = json.loads(args.measurement_lock.read_bytes())
    spec = lock["workloads"]["APP09"]["soak"]
    seconds, rate = spec["seconds"], spec["arrival_rps"]
    workers = json.loads(corpus_path.read_bytes())["APP09"]["concurrency"]
    assert (seconds, rate, workers) == (1800, 512, 4)
    assert os.sched_getaffinity(0) == {8, 10}
    assert os.listdir("/sys/class/net") == ["lo"]
    assert not any(key.startswith(("PYR_HTTP_", "PYR_V179_")) for key in os.environ)
    assert "PYRUSTC_HTTP_LOG" not in os.environ and "LD_PRELOAD" not in os.environ
    os.sched_setaffinity(0, {10})

    wire = json.loads(wire_path.read_bytes())
    cases, expected = P["workload"]("APP09", wire)
    stream_cases = {i for i, case in enumerate(cases) if case == Q["STREAM_GET"]}
    symbol = V179["S"]["journal_symbol"](binary)
    args.out.mkdir()
    log = args.out / "service.log"
    valid, errors = Counter(), Counter()
    pending = deque()

    def collect():
        kind, future = pending.popleft()
        failure = future.result()
        if failure is None:
            valid[kind] += 1
        else:
            errors[failure] += 1

    Q["dump"](args.out / "protocol.json", {"seconds": seconds, "rps": rate, "workers": workers,
        "baseline_oracle": receipt["wire"]["cpython"], "elf": Q["sha"](binary), "log_mode": "default",
        "cpus": [8, 10], "stack_bytes": 8 * 1024 * 1024})
    with P["server"]([str(binary)], "native", log, 8) as (port, pid):
        assert Q["REQUEST"](port, Q["HEALTH"]) == wire["APP08"]["output"]["concurrent_health"]
        address = V179["journal_address"](pid, binary, symbol)

        def send(kind, due):
            try:
                observed, *_ = P["status_and_body"](port, cases[kind], due)
                return None if P["comparable"](observed, cases[kind], expected[kind]) else "mismatch"
            except (OSError, ValueError) as error:
                return type(error).__name__

        with open(f"/proc/{pid}/mem", "rb", buffering=0) as memory, (args.out / "resources.jsonl").open("x") as raw:
            mem = memory.fileno()
            time.sleep(.1)
            idle = V179["sample"](pid, mem, address, 0)
            assert idle["journal_entries"] == 0
            print(json.dumps({"phase": "idle", **idle}), file=raw, flush=True)
            interval = spec["resource_sample_seconds"] * 1_000_000_000
            with ThreadPoolExecutor(max_workers=workers) as pool:
                start = time.perf_counter_ns()
                next_sample = start + interval
                max_delay = 0
                for index in range(seconds * rate):
                    if len(pending) == workers:
                        collect()
                    due = start + index * 1_000_000_000 // rate
                    delay = due - time.perf_counter_ns()
                    if delay > 0:
                        time.sleep(delay / 1_000_000_000)
                    dispatched = time.perf_counter_ns()
                    max_delay = max(max_delay, dispatched - due)
                    kind = index % len(cases)
                    pending.append((kind, pool.submit(send, kind, due)))
                    if dispatched >= next_sample:
                        elapsed = (dispatched - start) // 1_000_000_000
                        snapshot = V179["sample"](pid, mem, address, sum(valid.values()))
                        print(json.dumps({"elapsed_s": elapsed, "submitted": index + 1,
                            "max_dispatch_delay_ns": max_delay, **snapshot}), file=raw, flush=True)
                        print(f"APP09 {elapsed}/{seconds}s valid={sum(valid.values())} errors={sum(errors.values())}", flush=True)
                        next_sample += interval
                while pending:
                    collect()
            load_ns = time.perf_counter_ns() - start
            time.sleep(spec["drain"]["seconds"])
            drained = V179["sample"](pid, mem, address, sum(valid.values()))
            events = V179["read_journal"](mem, address)
            print(json.dumps({"phase": "drained", **drained}), file=raw, flush=True)

    streams = sum(valid[index] for index in stream_cases)
    assert "pyrustc_http request=" not in log.read_text()
    Q["dump"](args.out / "findings.json", {"load_ns": load_ns, "valid": dict(valid), "errors": dict(errors),
        "idle": idle, "drained": drained, "journal": events, "completed_streams": streams,
        "process_exit": 0})
    assert not errors and sum(valid.values()) == seconds * rate, errors
    assert drained["fd"] == idle["fd"], (idle, drained)
    assert events["counts"] == {"stream:chunk": streams * 3, "stream:closed": streams}
    print(f"APP09 completed {sum(valid.values())} requests and {streams} streams", flush=True)


if __name__ == "__main__":
    main()
