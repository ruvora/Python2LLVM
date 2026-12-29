"""Collect unscored CPU stacks and matched memory snapshots for the catalog workloads."""

from argparse import ArgumentParser
from collections import defaultdict
from pathlib import Path
import signal
import subprocess
import time

from catalogs import Case, CARD_ROOT, INITIAL_PRODUCTS, workload
from harness import digest, dump, pin_pair, process_clock, server


def memory(pid):
    proc = Path(f"/proc/{pid}")
    status_fields = {"VmRSS", "VmHWM", "RssAnon", "RssFile", "RssShmem", "VmData"}
    status = {key: int(value.split()[0]) for line in (proc / "status").read_text().splitlines()
              if (key := line.partition(":")[0]) in status_fields
              for value in [line.partition(":")[2]]}
    file = proc / "smaps"
    mappings = defaultdict(int)
    by_segment = defaultdict(int)
    executable = str((proc / "exe").resolve())
    kind = ""
    segment = ""
    for line in file.read_text().splitlines():
        columns = line.split(maxsplit=5)
        if columns and "-" in columns[0] and len(columns) >= 5:
            name = columns[5] if len(columns) == 6 else ""
            kind = "executable" if name == executable else "heap" if name == "[heap]" else (
                "other_file" if name.startswith("/") else "anonymous")
            segment = (Path(name).name if name else "[anonymous]") + " " + columns[1]
        elif line.startswith("Rss:"):
            rss = int(columns[1])
            mappings[kind] += rss
            by_segment[segment] += rss
    return {"status_kib": status, "mapped_rss_kib": dict(sorted(mappings.items())),
            "resident_segments_kib": dict(sorted(by_segment.items()))}


def sample(app, arm, exe, out, stacks):
    label = f"{app}-{arm}"
    command = [exe, "--listen", "127.0.0.1:{port}"] if arm == "native" else [exe, app, "{port}"]
    with server(command, out / f"{label}-server.log", 4) as (port, pid):
        empty = Case("GET", f"{CARD_ROOT}/summary", 200, {"size": 0}) if app == "a8a" else (
            Case("GET", "/products/", 200, INITIAL_PRODUCTS))
        empty.run(port)
        before_memory = memory(pid)
        profile = out / f"{label}.perf.data"
        with (out / f"{label}-perf.log").open("wb") as log:
            perf = subprocess.Popen(["perf", "record", "-e", "cpu-clock:u", "-F", "999",
                                     "--call-graph", "dwarf,4096", "-p", str(pid), "-o", profile],
                                    stdout=log, stderr=log) if stacks else None
            if perf is not None:
                time.sleep(.20)
                assert perf.poll() is None, log.name
            clock = process_clock(pid)
            start = time.clock_gettime_ns(clock)
            try:
                workload(app, 8192, 4, lambda case, _: case.run(port), lambda case: case.run(port))
                cpu = time.clock_gettime_ns(clock) - start
            finally:
                if perf is not None:
                    perf.send_signal(signal.SIGINT)
                    assert perf.wait(timeout=15) in (0, -signal.SIGINT)
        final = memory(pid)
        assert final["status_kib"]["VmHWM"] >= before_memory["status_kib"]["VmHWM"]
    if stacks:
        with (out / f"{label}-symbols.txt").open("wb") as file:
            subprocess.run(["perf", "report", "--stdio", "--no-children", "--percent-limit", "0.5",
                            "-g", "none", "-i", profile], stdout=file, check=True)
        with (out / f"{label}-stacks.txt").open("wb") as file:
            subprocess.run(["perf", "report", "--stdio", "--children", "--percent-limit", "2",
                            "--call-graph", "graph,2,10", "-i", profile], stdout=file, check=True)
    return {"elf": digest(exe), "idle_after_probe": before_memory, "after_8192_and_final_state_probe": final,
            "cpu_ns_including_final_probe": cpu, "perf_sampling": stacks, "requests": 8192}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--successor", type=Path)
    parser.add_argument("--memory-only", action="store_true")
    args = parser.parse_args()
    pin_pair(4, 6)
    args.out.mkdir(parents=True)
    metrics = {}
    for app in ("a8a", "a8b"):
        for arm, exe in (("rust", args.stage / "rust-a8"),
                         ("native", (args.successor or args.stage) / app)):
            metrics[f"{app}-{arm}"] = sample(app, arm, exe, args.out, not args.memory_only)
            dump(args.out / "summary.json", metrics)


if __name__ == "__main__":
    main()
