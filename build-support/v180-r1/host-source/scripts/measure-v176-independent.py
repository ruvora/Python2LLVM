"""Measure two standalone V176 I/O workloads against equivalent Rust arms."""
import asyncio
from contextlib import contextmanager
from itertools import permutations
import json
import os
from pathlib import Path
import select
import shutil
from statistics import median
import subprocess
import sys
import tempfile
import time

if sys.argv[1:] == ["--peer"]:
    async def serve():
        def peer(byte):
            async def exchange(_reader, writer):
                try:
                    for _ in range(2):
                        writer.write(byte * 64)
                        await writer.drain()
                        await asyncio.sleep(0)
                finally:
                    writer.close()
                    await writer.wait_closed()
            return exchange
        first = await asyncio.start_server(peer(b"A"), "127.0.0.1", 0, backlog=128)
        second = await asyncio.start_server(peer(b"B"), "127.0.0.1", 0, backlog=128)
        async with first, second:
            print(*(server.sockets[0].getsockname()[1] for server in (first, second)), flush=True)
            await asyncio.Event().wait()
    asyncio.run(serve())
    raise SystemExit(0)

root = Path.cwd()
sys.path.insert(0, str(root / "native/tests"))
from benchmark import rss_probe, run, save
from confirm_v169_r12 import condition
from measure_v166_relative import sha
from measure_v171_record_fields import preamble, summarize_new
from regress_v164 import retain_output_hash

stage = Path("/out")
build = stage / "r176-independent-build"
preflight = "--preflight" in sys.argv[1:]
default_receipt = "r176-independent-linux-preflight" if preflight else "r176-independent-linux-confirm"
receipt = stage / os.environ.get("PYRUSTC_V176_EVIDENCE", default_receipt)
receipt.mkdir()
probe = root / "target/native-v160/stabilized-bench/peak-rss"
cpu, peer_cpu = 2, 0
preamble(cpu)
assert sorted(os.listdir("/sys/class/net")) == ["lo"]
assert Path("/sys/devices/system/cpu/cpu2/topology/thread_siblings_list").read_text().strip() == "2-3"
run_dir = Path("/measure") / receipt.name
run_dir.mkdir()
for name in ("native-file", "native-nested", "practical", "same-c-storage", "payload.bin"):
    shutil.copy2(build / name, run_dir / name)
    assert sha(build / name) == sha(run_dir / name)
os.chdir(run_dir)

protocol = {
    "classification": "preflight" if preflight else "confirmatory",
    "cpu": cpu, "peer_cpu": peer_cpu, "floor_ns_per_arm": 100_000_000,
    "pairs_per_phase": 3 if preflight else 30, "rss_pairs": 2 if preflight else 15,
    "kernel": os.uname().release,
    "file_storage": "regular file on Linux tmpfs",
    "compiler_sha256": sha(build / "compiler"),
    "runtime_image": os.environ["PYRUSTC_IO_TOOLCHAIN"],
    "rss_probe_sha256": sha(probe),
    "source_evidence": {name: sha(build / name) for name in ("file.py", "nested.receive.ll", "payload.bin")},
    "cases": {},
}


@contextmanager
def peer():
    with (receipt / "peer.stderr").open("wb") as faults:
        process = subprocess.Popen([sys.executable, __file__, "--peer"], stdout=subprocess.PIPE,
                                   stderr=faults, preexec_fn=lambda: os.sched_setaffinity(0, {peer_cpu}))
        try:
            ready, _, _ = select.select([process.stdout], [], [], 10)
            assert ready
            a, b = process.stdout.readline().split()
            yield tuple(value.decode() for value in (a, b))
        finally:
            process.terminate()
            process.wait(timeout=15)


def max_descriptors(command, count, expected):
    with tempfile.TemporaryFile() as stdin, tempfile.TemporaryFile() as stdout:
        stdin.write(f"{count}\n".encode())
        stdin.seek(0)
        process = subprocess.Popen(command, stdin=stdin, stdout=stdout, stderr=subprocess.STDOUT)
        peak = 0
        try:
            deadline = time.monotonic() + 35
            while process.poll() is None:
                assert time.monotonic() < deadline
                try:
                    peak = max(peak, len(os.listdir(f"/proc/{process.pid}/fd")))
                except FileNotFoundError:
                    break
                time.sleep(.001)
            assert process.wait(timeout=2) == 0
            stdout.seek(0)
            assert stdout.read().decode() == expected
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
    return peak


def expected(case, count):
    return f"{count * (4186 if case == 'file' else 387)}\n"


with peer() as ports:
    cases = {"file": (120_000, ()), "nested": (6000, ports)}
    commands = {}
    for case, (count, arguments) in cases.items():
        native = [run_dir / "native-file"] if case == "file" else [run_dir / "native-nested", "nested", *ports]
        arms = commands[case] = {
            "native": native,
            "practical": [run_dir / "practical", case, *arguments],
            "same_c_storage": [run_dir / "same-c-storage", case, *arguments],
        }
        protocol["cases"][case] = dict(
            input=count, commands={name: list(map(str, command)) for name, command in arms.items()},
            elfs={name: sha(arm[0]) for name, arm in arms.items()}, batch=8 if case == "nested" else 1,
            expected_output=expected(case, count),
        )
    save(receipt / "protocol.json", protocol)
    overall = {}
    for case, (count, _) in cases.items():
        arms = commands[case]
        folder = receipt / case
        folder.mkdir()
        for test in (0, 1, 8, 17):
            for arm in arms.values():
                sample = run(arm, test, split_cpu=True)
                assert sample["status"] == 0 and sample["output"] == expected(case, test), (case, arm, sample)
        before = condition(cpu)
        orders = list(permutations(arms))
        paired, net = [], []
        for trial in range(protocol["pairs_per_phase"]):
            row, costs = {}, {}
            for arm in orders[trial % len(orders)]:
                inputs = (0, count) if trial % 2 == 0 else (count, 0)
                samples = {n: run(arms[arm], n, split_cpu=True) for n in inputs}
                assert all(s["status"] == 0 and s["output"] == expected(case, n) for n, s in samples.items()), samples
                costs[arm] = samples[count]["cpu_ns"] - samples[0]["cpu_ns"]
                row[arm] = {n: retain_output_hash(s) for n, s in samples.items()}
            paired.append(row)
            net.append(costs)
            if trial % 5 == 4:
                print(case, trial + 1, "/", protocol["pairs_per_phase"], flush=True)
        save(folder / "cpu.json", paired)
        memory = []
        for index in range(protocol["rss_pairs"]):
            row = {arm: rss_probe(probe, arms[arm], count, timeout=90) for arm in orders[index % len(orders)]}
            assert all(record["output"] == expected(case, count) for record in row.values())
            memory.append({arm: retain_output_hash(record) for arm, record in row.items()})
        save(folder / "rss.json", memory)
        result = summarize_new(net, memory, protocol, {}, before, condition(cpu))
        result.update(cpu_sha256=sha(folder / "cpu.json"), rss_sha256=sha(folder / "rss.json"),
                      protocol_sha256=sha(receipt / "protocol.json"))
        result["median_net_wall_ns"] = {
            arm: median(pair[arm][count]["wall_ns"] - pair[arm][0]["wall_ns"] for pair in paired) for arm in arms
        }
        fd_count = 1_000 if case == "nested" else 12_000
        result["sampled_max_descriptors"] = {
            arm: max_descriptors(command, fd_count, expected(case, fd_count)) for arm, command in arms.items()
        }
        save(folder / "results.json", result)
        overall[case] = result
        print(case, json.dumps(result), flush=True)
    save(receipt / "results.json", overall)
