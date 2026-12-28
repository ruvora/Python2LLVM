"""Exercise the frozen Native APP09 service for the locked 30 minutes."""

from argparse import ArgumentParser
from collections import Counter, deque
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import runpy
import struct
import tempfile
import time
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / "pilot-v179-service.py"))
S = runpy.run_path(str(HERE / "profile-v179-stream-retention.py"))
Q = P["Q"]
APPEND_EVENTS = {"stream:chunk", "stream:closed"}
STATE = struct.Struct("<QQQ")
SLOT = struct.Struct("<QQQ")


def journal_address(pid, binary, symbol):
    with Path(f"/proc/{pid}/maps").open() as maps:
        rows = [line.split(maxsplit=5) for line in maps]
    return next(int(row[0].split("-")[0], 16) + symbol for row in rows
                if len(row) == 6 and row[2] == "00000000" and row[5].strip() == str(binary))


def describe(mem, address):
    state, = struct.unpack("<Q", os.pread(mem, 8, address))
    descriptor, = struct.unpack("<Q", os.pread(mem, 8, state))
    return STATE.unpack(os.pread(mem, STATE.size, descriptor))


def sample(pid, mem, address, delivered):
    _, count, capacity = describe(mem, address)
    return {"delivered": delivered, **S["memory"](pid), "journal_entries": count,
            "journal_slots": capacity, "journal_bytes": capacity * SLOT.size}


def read_journal(mem, address):
    data, count, capacity = describe(mem, address)
    values = os.pread(mem, count * SLOT.size, data)
    assert len(values) == count * SLOT.size and count <= capacity
    literals = {}
    names = Counter()
    digest = hashlib.sha256()
    for pointer, owner, shape in SLOT.iter_unpack(values):
        kind = shape & 31
        size = shape >> 34
        assert owner == 0 and kind == 9 and (shape >> 5) & ((1 << 29) - 1) == size
        if (pointer, size) not in literals:
            literals[pointer, size] = os.pread(mem, size, pointer).decode("ascii")
        name = literals[pointer, size]
        assert name in APPEND_EVENTS, name
        names[name] += 1
        assert names["stream:chunk"] >= 3 * names["stream:closed"]
        digest.update(name.encode("ascii") + b"\n")
    return {"counts": dict(names), "digest": digest.hexdigest(), "journal_slots": capacity,
            "journal_bytes": capacity * SLOT.size, "owned_event_string_bytes": 0,
            "static_string_bytes": sum(len(name) for name in literals.values())}


def scan_trace(log):
    counts = Counter()
    digest = hashlib.sha256()
    with log.open(encoding="utf-8") as stream:
        for line in stream:
            line = line.rstrip("\n")
            if line in APPEND_EVENTS:
                digest.update(line.encode("ascii") + b"\n")
                counts[line] += 1
            elif line.startswith(("app:drop:", "app:cancel:", "wire:accepted:", "wire:final-accepted:")):
                counts[line] += 1
            elif line in ("app:shutdown", "resource:shutdown"):
                counts[line] += 1
    return counts, digest.hexdigest()


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("frozen", type=Path)
    parser.add_argument("qualification", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--journal-symbol", type=lambda value: int(value, 16), required=True)
    args = parser.parse_args()
    frozen = json.loads((args.frozen / "freeze.json").read_bytes())
    binary = (args.frozen / "a7a/app").resolve()
    assert Q["sha"](binary) == frozen["artifacts"]["a7a/app"]
    lock = json.loads((args.frozen / "evidence/measurement-lock.json").read_bytes())
    qualified = json.loads((args.qualification / "qualification.json").read_bytes())
    wire_path = args.qualification / "cpython-wire.json"
    assert Q["sha"](wire_path) == qualified["wire"]["cpython"]
    assert Q["sha"](binary) == qualified["elf"]["native"]["a7a"]
    assert Q["sha"](args.qualification / "qualification.json") == frozen["artifacts"]["evidence/qualification.json"]
    wire = json.loads(wire_path.read_bytes())
    corpus = json.loads((args.qualification / "corpus.json").read_bytes())
    assert Q["sha"](args.qualification / "corpus.json") == qualified["corpus"]
    spec = lock["workloads"]["APP09"]["soak"]
    seconds, rate = spec["seconds"], spec["arrival_rps"]
    workers = corpus["APP09"]["concurrency"]
    assert seconds == 1800 and rate == 512 and workers == 4
    assert os.sched_getaffinity(0) == {8, 10} and sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {10})
    payloads, oracle = P["workload"]("APP09", wire)
    stream_cases = {index for index, payload in enumerate(payloads) if payload == Q["STREAM_GET"]}
    symbol = args.journal_symbol
    args.out.mkdir()
    Q["dump"](args.out / "protocol.json", {"seconds": seconds, "arrival_rps": rate,
        "workers": workers, "resources_every_seconds": spec["resource_sample_seconds"],
        "cpus": [8, 10], "trace": "frozen ELF with built-in stream trace",
        "native": Q["sha"](binary), "corpus": qualified["corpus"], "journal_symbol": symbol})
    snapshots = args.out / "resources.jsonl"
    failures = Counter()
    completed = Counter()
    pending = deque()

    def collect():
        index, future = pending.popleft()
        outcome = future.result()
        (completed if outcome == "valid" else failures)[index if outcome == "valid" else outcome] += 1

    with tempfile.TemporaryDirectory() as temporary:
        log = Path(temporary) / "native.log"
        with patch.dict(os.environ, PYR_HTTP_A4_TRACE="1"), P["server"]([str(binary)], "native", log, 8) as (port, pid):
            def request(index, due):
                case = payloads[index]
                try:
                    observed, *_ = P["status_and_body"](port, case, due)
                    return "valid" if P["comparable"](observed, case, oracle[index]) else "mismatch"
                except (OSError, ValueError) as error:
                    return type(error).__name__

            # Validate the health handshake without adding an event to the measured journal.
            assert Q["REQUEST"](port, Q["HEALTH"]) == wire["APP08"]["output"]["concurrent_health"]
            address = journal_address(pid, binary, symbol)
            with open(f"/proc/{pid}/mem", "rb", buffering=0) as memory, snapshots.open("x", encoding="utf-8") as raw:
                mem = memory.fileno()
                time.sleep(.1)
                initial = sample(pid, mem, address, 0)
                assert initial["journal_entries"] == 0
                print(json.dumps({"phase": "idle", **initial}), file=raw, flush=True)
                with ThreadPoolExecutor(max_workers=workers) as pool:
                    start = time.perf_counter_ns()
                    interval = spec["resource_sample_seconds"] * 1_000_000_000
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
                        kind = index % len(payloads)
                        pending.append((kind, pool.submit(request, kind, due)))
                        if dispatched >= next_sample:
                            elapsed = (dispatched - start) // 1_000_000_000
                            row = {"elapsed_s": elapsed, "submitted": index + 1, "max_dispatch_delay_ns": max_delay,
                                   **sample(pid, mem, address, sum(completed.values()))}
                            print(json.dumps(row), file=raw, flush=True)
                            print(f"APP09 soak {elapsed}/{seconds}s", flush=True)
                            next_sample += interval
                    while pending:
                        collect()
                load_ns = time.perf_counter_ns() - start
                time.sleep(spec["drain"]["seconds"])
                drained = sample(pid, mem, address, sum(completed.values()))
                events = read_journal(mem, address)
                print(json.dumps({"phase": "drained", **drained}), file=raw, flush=True)
        counters, sequence = scan_trace(log)
        issued_streams = sum(completed[index] for index in stream_cases)
        assert not failures and sum(completed.values()) == seconds * rate, failures
        assert issued_streams * 4 == drained["journal_entries"]
        assert drained["fd"] == initial["fd"], (initial["fd"], drained["fd"])
        assert events["counts"] == {"stream:chunk": issued_streams * 3, "stream:closed": issued_streams}
        assert events["digest"] == sequence
        assert counters["app:drop:stream"] == counters["wire:final-accepted:4"] == issued_streams
        assert counters["app:cancel:stream"] == 0
        for number in range(1, 4):
            assert counters[f"wire:accepted:{number}"] == issued_streams
        Q["dump"](args.out / "findings.json", {"load_ns": load_ns, "requests": dict(completed),
            "failures": dict(failures), "idle": initial, "drained": drained, "journal": events,
            "trace_counts": dict(counters), "completed_stream_frame_balance": 0,
            "unverified": ["individual heap-token inventory", "app journal release witness", "unexplained RSS trend"]})
        # The line-buffered trace stayed off the workspace mount during service load.
        import shutil
        shutil.copyfile(log, args.out / "native.log")
    print("APP09 soak evidence collected", flush=True)


if __name__ == "__main__":
    main()
