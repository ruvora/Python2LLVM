"""Compare short same-ELF latency traces on a selected server/client CPU pair."""

from argparse import ArgumentParser
import math
from pathlib import Path
import runpy
import time

from harness import digest, dump, load, pin_pair
from run_confirmation import auth_sample


def cpu_ticks(cpus):
    ticks = {}
    for line in Path("/proc/stat").read_text().splitlines():
        label, *values = line.split()
        if label in cpus:
            counts = list(map(int, values[:8]))
            ticks[label] = sum(counts), counts[3] + counts[4]
    return ticks


def busy_between(before, after):
    return {
        cpu: 1 - (after[cpu][1] - idle) / (after[cpu][0] - total)
        for cpu, (total, idle) in before.items() if after[cpu][0] > total
    }


def siblings(cpu):
    text = Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list").read_text().strip()
    return text, {
        f"cpu{entry}"
        for interval in text.split(",")
        for first, _, last in [interval.partition("-")]
        for entry in range(int(first), int(last or first) + 1)
    }


def p95(values):
    return sorted(values)[math.ceil(.95 * len(values)) - 1]


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--history", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cpus", type=int, nargs=2, required=True, metavar=("SERVER", "CLIENT"))
    args = parser.parse_args()
    server, client = args.cpus
    pin_pair(server, client)
    args.out.mkdir()
    server_topology, server_cpus = siblings(server)
    client_topology, client_cpus = siblings(client)
    cpus = server_cpus | client_cpus
    binary = args.history / "target/native-v179/a1/controls-v3/a7a"
    wire = args.history / "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
    pilot = runpy.run_path(str(args.history / "scripts/pilot-v179-service.py"))
    command = [binary, "{port}"]
    rows = []
    for pair in range(1, 5):
        for arm in (("a", "b") if pair % 2 else ("b", "a")):
            start = cpu_ticks(cpus)
            time.sleep(.25)
            idle = busy_between(start, cpu_ticks(cpus))
            throttle = Path("/sys/fs/cgroup/cpu.stat")
            before = throttle.read_text()
            sample = auth_sample(pilot, load(wire), command, args.out / f"{pair:02}-{arm}.log",
                                 server, 512, 16, 512)
            events = [event for event in sample["events"] if event.get("valid")]
            rows.append({
                "pair": pair, "arm": arm, "valid": sample["valid"],
                "p95_ns": sample["p95_ns"],
                "dispatch_p95_ns": p95([e["dispatch_ns"] for e in events]) if events else None,
                "dispatch_to_first_byte_p95_ns": p95([
                    e["first_byte_ns"] - e["dispatch_ns"] for e in events
                ]) if events else None,
                "guest_cpu_busy_before": idle,
                "cgroup_cpu_before": before, "cgroup_cpu_after": throttle.read_text(),
            })
    dump(args.out / "probe.json", {
        "scope": "unscored short environment probe", "binary": digest(binary), "wire": digest(wire),
        "cpus": args.cpus, "thread_siblings": [server_topology, client_topology],
        "requests_per_arm": 512, "rate": 512, "rows": rows,
    })


if __name__ == "__main__":
    main()
