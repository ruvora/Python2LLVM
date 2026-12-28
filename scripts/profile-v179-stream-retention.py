"""Diagnose APP09 application-lifetime stream events on the frozen S09 ELF."""

from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import runpy
import struct
import subprocess
import time
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parent
Q = runpy.run_path(str(SCRIPTS / "qualify-v179-a1.py"))
PILOT = runpy.run_path(str(SCRIPTS / "pilot-v179-service.py"))
ROOT = SCRIPTS.parent
V178 = ROOT / "target/native-v178"
BATCHES = (128, 384, 1536)


def memory(pid):
    status = {}
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        name, _, rest = line.partition(":")
        if name in ("VmRSS", "VmHWM", "RssAnon"):
            status[name] = int(rest.split()[0])
    return {"memory_kib": status, "fd": len(os.listdir(f"/proc/{pid}/fd"))}


def events(path):
    lines = path.read_text().splitlines()
    return {name: lines.count(name) for name in ("stream:chunk", "stream:closed", "app:drop:stream")}


def journal_symbol(executable):
    symbols = subprocess.check_output(["nm", "--defined-only", executable], text=True)
    offsets = [int(line.split()[0], 16) for line in symbols.splitlines()
               if line.endswith(" b app_state")]
    assert len(offsets) == 1, "expected one S09 stream app-state symbol"
    return offsets[0]


def journal(pid, executable, symbol, expected):
    maps = Path(f"/proc/{pid}/maps").read_text().splitlines()
    mappings = [row.split(maxsplit=5) for row in maps]
    bases = [int(fields[0].split("-")[0], 16) for fields in mappings
             if len(fields) == 6 and int(fields[2], 16) == 0 and Path(fields[5]) == executable]
    assert len(bases) == 1, "expected a single main executable base"
    # Inspect only the known app-state field and its list in our child process.
    # The frozen LLVM shape stores the list pointer at field offset 0.
    fd = os.open(f"/proc/{pid}/mem", os.O_RDONLY)
    try:
        state, = struct.unpack("<Q", os.pread(fd, 8, bases[0] + symbol))
        descriptor, = struct.unpack("<Q", os.pread(fd, 8, state))
        data, count, capacity = struct.unpack("<QQQ", os.pread(fd, 24, descriptor))
        assert count == expected and count <= capacity, (count, capacity, expected)
        slot = struct.Struct("<QQQQQ")  # PyrKeyView from the frozen wide list.
        owners = [owner for _, _, _, _, owner in slot.iter_unpack(
            os.pread(fd, count * slot.size, data) if count else b"") if owner]
        return {"entries": count, "capacity": capacity, "buffer_bytes": capacity * slot.size,
                "non_null_owner_slots": len(owners), "distinct_owner_tokens": len(set(owners))}
    finally:
        os.close(fd)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("lock", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--snapshot-list", action="store_true",
                        help="inspect the known read-only S09 app-state list after each drain")
    args = parser.parse_args()
    plan = json.loads(args.lock.read_bytes())
    assert plan["inputs"]["baseline"] == Q["sha"](Q["BASELINE"])
    server_cpu, load_cpu = plan["timing"]["cpus"]
    assert os.sched_getaffinity(0) == {server_cpu, load_cpu}
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {load_cpu})
    exact = V178 / "r178-s09/cpu-candidate/a7a/app"
    assert Q["sha"](exact) == plan["inputs"]["elf"]["native"]["a7a"]
    component = V178 / "a5/matrix-o2/stream"
    source = component / "verified-leaf.py"
    ir = component / "leaf.ll"
    manifest = json.loads((V178 / "r178-s09/a7a/build.json").read_bytes())
    assert Q["sha"](component / "app-http.o") == manifest["objects"][
        "target/native-v178/a5/matrix-o2/stream/app-http.o"
    ]
    assert "state.events.append(event)" in source.read_text() and "pyr_native_ref_list_append_layout" in ir.read_text()
    symbol = journal_symbol(exact) if args.snapshot_list else None
    host = ROOT / "web-runtime/native-http/http_a4_stream.c"
    lifetime = host.read_text()
    assert "app_state = pyr_a4_open(trace)" in lifetime and "pyr_a4_drop(app_state)" in lifetime
    args.out.mkdir()
    log = args.out / "native-trace.log"
    snapshots = []
    with patch.dict(os.environ, PYR_HTTP_A4_TRACE="1"), PILOT["server"](
        [str(exact)], "native", log, server_cpu
    ) as (port, pid):
        Q["REQUEST"](port, Q["HEALTH"])
        time.sleep(.05)
        snapshots.append({"responses": 0, **memory(pid), **events(log)})
        if symbol is not None:
            snapshots[-1]["journal"] = journal(pid, exact, symbol, 0)
        completed = 0
        with ThreadPoolExecutor(max_workers=8) as pool:
            for batch in BATCHES:
                for reply in pool.map(lambda _: Q["REQUEST"](port, Q["STREAM_GET"]), range(batch)):
                    assert reply["status"] == 200 and reply["body_hex"] == b"first\nsecond\nthird\n".hex()
                    assert reply["headers"]["x-reference-framework"] == "fastapi"
                completed += batch
                until = time.monotonic() + 3
                while events(log)["app:drop:stream"] != completed:
                    assert time.monotonic() < until
                    time.sleep(.01)
                time.sleep(.05)
                count = events(log)
                assert count == {"stream:chunk": 3 * completed, "stream:closed": completed, "app:drop:stream": completed}
                snapshots.append({"responses": completed, **memory(pid), **count})
                if symbol is not None:
                    snapshots[-1]["journal"] = journal(pid, exact, symbol, completed * 4)
    Q["dump"](args.out / "findings.json", {
        "diagnostic_only": True, "lock": Q["sha"](args.lock), "native": Q["sha"](exact),
        "generated_source": Q["sha"](source), "generated_ir": Q["sha"](ir),
        "application_state_lifetime_source": Q["sha"](host), "trace_sha256": Q["sha"](log),
        "snapshots": snapshots, "logical_event_entries_appended": completed * 4,
        "scope": "gen-only state journal entries, completed stream drops, and idle process observations",
    })
    print(json.dumps(snapshots), flush=True)


if __name__ == "__main__":
    main()
