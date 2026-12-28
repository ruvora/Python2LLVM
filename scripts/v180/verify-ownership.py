"""Check post-drain allocations on the exact Native APP09 ELF."""

from argparse import ArgumentParser
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import runpy
import signal
import struct
import subprocess
import time
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
S = runpy.run_path(str(HERE.parent / "soak-v179-app09.py"))
P, Q = S["P"], S["Q"]
SLOT = struct.Struct("<QQ")
SLOTS = 65536
WARMUP = 512
REQUESTS = 8192


def read_live(pid, fd, library, symbols):
    array = S["journal_address"](pid, library, symbols["pyr_v180_allocations"])
    overflow = S["journal_address"](pid, library, symbols["pyr_v180_ledger_overflow"])
    assert os.pread(fd, 4, overflow) == b"\0" * 4
    raw = os.pread(fd, SLOTS * SLOT.size, array)
    assert len(raw) == SLOTS * SLOT.size
    return {address: size for address, size in SLOT.iter_unpack(raw) if address > 1}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("qualification", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    wire_path = args.qualification / "cpython-wire.json"
    receipt = json.loads((args.qualification / "qualification.json").read_bytes())
    assert Q["sha"](wire_path) == receipt["wire"]["cpython"]
    cases, expected = P["workload"]("APP09", json.loads(wire_path.read_bytes()))
    args.out.mkdir()
    library = (args.out / "ledger.so").resolve()
    subprocess.run(["cc", "-O2", "-std=gnu11", "-fPIC", "-shared", "-Wall", "-Wextra", "-Werror",
                    HERE / "ownership-ledger.c", "-o", library], check=True)
    symtab = subprocess.check_output(["nm", "-D", "--defined-only", library], text=True)
    symbols = {row[2]: int(row[0], 16) for line in symtab.splitlines()
               if len(row := line.split()) == 3}
    log = args.out / "service.log"
    assert os.sched_getaffinity(0) == {0, 2}
    os.sched_setaffinity(0, {2})
    with patch.dict(os.environ, LD_PRELOAD=str(library)), P["server"]([str(binary)], "native", log, 0) as (port, pid):
        def exercise(index):
            kind = index % len(cases)
            reply, *_ = P["status_and_body"](port, cases[kind], time.perf_counter_ns())
            assert P["comparable"](reply, cases[kind], expected[kind]), kind

        with ThreadPoolExecutor(max_workers=4) as pool:
            for _ in pool.map(exercise, range(WARMUP)):
                pass
            os.kill(pid, signal.SIGUSR1)
            Q["STREAM"]["wait"](log, "V180_LEDGER_ARMED")
            for _ in pool.map(exercise, range(REQUESTS)):
                pass

        time.sleep(.3)
        with open(f"/proc/{pid}/mem", "rb", buffering=0) as memory:
            fd = memory.fileno()
            address = S["journal_address"](pid, binary, S["S"]["journal_symbol"](binary))
            journal, entries, capacity = S["describe"](fd, address)
            streams = sum(case == Q["STREAM_GET"] for case in cases) * (WARMUP + REQUESTS) // len(cases)
            assert entries == streams * 4
            first = read_live(pid, fd, library, symbols)
            time.sleep(.1)
            live = read_live(pid, fd, library, symbols)
            assert live == first
            assert S["read_journal"](fd, address)["owned_event_string_bytes"] == 0
        assert live.pop(journal) == capacity * 24
        report = {"warmup_requests": WARMUP, "requests": REQUESTS, "journal_entries": entries,
                  "new_live_request_allocations": len(live), "sizes": dict(Counter(live.values())),
                  "app_journal_allocations": 1}
        assert not live, report
    Q["dump"](args.out / "findings.json", report)
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
