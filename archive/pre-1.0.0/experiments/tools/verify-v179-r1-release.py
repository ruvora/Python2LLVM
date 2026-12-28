"""Check deallocation and leak diagnostics on the exact frozen service ELF."""

from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import os
import runpy
import signal
import struct
import subprocess
import time
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
S = runpy.run_path(str(HERE / "soak-v179-app09.py"))
P = S["P"]
Q = S["Q"]
WITNESS = ["V179_RELEASE_ARMED", "V179_RELEASE_SLOTS", "V179_RELEASE_DESCRIPTOR", "V179_RELEASE_STATE"]


def check_release(binary, wire, directory):
    probe = directory / "release-witness.so"
    subprocess.run(["cc", "-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror",
                    HERE / "v179-journal-release-witness.c", "-o", probe], check=True)
    symbol = S["S"]["journal_symbol"](binary)
    targets = directory / "targets.bin"
    log = directory / "release.log"
    cases, expected = P["workload"]("APP09", wire)
    streams = sum(case == Q["STREAM_GET"] for case in cases) * 1024
    with patch.dict(os.environ, LD_PRELOAD=str(probe), PYR_V179_RELEASE_WITNESS=str(targets),
                    PYR_HTTP_A4_TRACE="1"), P["server"]([str(binary)], "native", log, 0) as (port, pid):
        def request(index):
            key = index % len(cases)
            observed, *_ = P["status_and_body"](port, cases[key], time.perf_counter_ns())
            assert P["comparable"](observed, cases[key], expected[key]), key

        with ThreadPoolExecutor(max_workers=4) as pool:
            for _ in pool.map(request, range(8192)):
                pass
        deadline = time.monotonic() + 10
        while S["scan_trace"](log)[0]["app:drop:stream"] != streams:
            assert time.monotonic() < deadline, "stream drain"
            time.sleep(.01)
        address = S["journal_address"](pid, binary, symbol)
        with open(f"/proc/{pid}/mem", "rb", buffering=0) as memory:
            mem = memory.fileno()
            state, = struct.unpack("<Q", os.pread(mem, 8, address))
            descriptor, = struct.unpack("<Q", os.pread(mem, 8, state))
            data, count, _ = S["describe"](mem, address)
            assert count == streams * 4
            assert struct.unpack("<Q", os.pread(mem, 8, state - 8)) == (1,)
            assert struct.unpack("<Q", os.pread(mem, 8, descriptor - 8)) == (1,)
            assert S["read_journal"](mem, address)["owned_event_string_bytes"] == 0
            targets.write_bytes(struct.pack("<QQQ", data, descriptor - 8, state - 8))
        os.kill(pid, signal.SIGUSR1)
        deadline = time.monotonic() + 3
        while WITNESS[0] not in log.read_text():
            assert time.monotonic() < deadline, "release witness not armed"
            time.sleep(.01)
    observed = [line for line in log.read_text().splitlines() if line.startswith("V179_RELEASE_")]
    assert observed == WITNESS, observed
    return {"app_requests": 8192, "completed_stream_frames": streams, "deallocations": observed[1:]}


def check_leaks(frozen, wire, directory):
    library = subprocess.check_output(["cc", "-print-file-name=liblsan.so"], text=True).strip()
    assert Path(library).is_file()
    log = directory / "lsan.log"
    with patch.dict(os.environ, LD_PRELOAD=library, LSAN_OPTIONS="detect_leaks=1:leak_check_at_exit=1:exitcode=97:verbosity=1"):
        result = P["measure"]("native", "APP09", {"native": frozen, "initial": None}, wire,
                              (8192, 4, None), log, 0)
    trace = log.read_text(errors="replace")
    assert result["valid"] == result["requests"] == 8192
    assert "Installed the sigaction" in trace and "LeakSanitizer" not in trace
    return {"workload": "APP09", "valid": result["valid"], "process_exit": 0}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    args = parser.parse_args()
    stage = args.stage.resolve()
    frozen = stage / "r1/frozen"
    binary = frozen / "a7a/app"
    manifest = json.loads((frozen / "freeze.json").read_bytes())
    assert Q["sha"](binary) == manifest["artifacts"]["a7a/app"]
    qualification = stage / "a3/s03-s04-qualification-01"
    wire_path = qualification / "cpython-wire.json"
    receipt = json.loads((qualification / "qualification.json").read_bytes())
    assert Q["sha"](wire_path) == receipt["wire"]["cpython"]
    assert Q["sha"](binary) == receipt["elf"]["native"]["a7a"]
    assert os.sched_getaffinity(0) == {0, 2} and sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {2})
    wire = json.loads(wire_path.read_bytes())
    output = stage / "r1/release-witness-01"
    output.mkdir()
    release = check_release(binary, wire, output)
    Q["dump"](output / "deallocations.json", release)
    print(json.dumps(release), flush=True)
    leaks = check_leaks(frozen, wire, output)
    Q["dump"](output / "lsan.json", leaks)
    print(json.dumps(leaks), flush=True)


if __name__ == "__main__":
    main()
