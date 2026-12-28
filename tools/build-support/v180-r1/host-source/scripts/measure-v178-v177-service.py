"""Measure V178's relative CPU time and peak RSS on the released V177 service mix."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from hashlib import file_digest, sha256
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import random
import resource
import socket
from statistics import median
import subprocess
import time


ROOT = Path(__file__).resolve().parents[1]
PAIRS = 30
REQUESTS = 12288
MINIMUM_CPU_NS = 10**9


def hash_file(path):
    with path.open("rb") as src:
        return file_digest(src, "sha256").hexdigest()


@contextmanager
def server(binary, arguments, log, cpu=0, port_suffix=()):
    def pin():
        os.sched_setaffinity(0, {cpu})
        resource.setrlimit(resource.RLIMIT_STACK, (8 * 1024 * 1024,) * 2)

    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    env = dict(os.environ, LANG="C.UTF-8", PYRUSTC_TRACE_NATIVE_PROFILE="1")
    with log.open("wb") as output, subprocess.Popen(
        [binary, *arguments, str(port), *port_suffix], preexec_fn=pin, stdout=output, stderr=output, env=env
    ) as proc:
        try:
            end = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=1):
                        break
                except ConnectionRefusedError:
                    if proc.poll() is not None or time.monotonic() > end:
                        raise RuntimeError(f"Service startup failed: {log}") from None
                    time.sleep(0.02)
            yield port, proc.pid
        finally:
            proc.terminate()
            proc.wait(timeout=10)
    assert proc.returncode == 0, log


def exchange(port, label, corpus):
    case = corpus["cases"][label]
    payload = case["body"]
    headers = {"Host": "reference.local", "Connection": "close"}
    headers.update(case.get("headers", {}))
    if payload is not None:
        headers["Content-Type"] = "application/json"
        payload = payload.encode()
    start = time.perf_counter_ns()
    with closing(HTTPConnection("127.0.0.1", port, timeout=8)) as client:
        client.request("GET" if payload is None else "POST", case["path"], payload, headers)
        reply = client.getresponse()
        body = reply.read()
        latency = time.perf_counter_ns() - start
        actual = {"status": reply.status, "content_type": reply.getheader("Content-Type"),
                  "framework": reply.getheader("x-reference-framework"), "body_sha256": sha256(body).hexdigest()}
    assert actual == corpus["oracle"][label], (label, actual, corpus["oracle"][label])
    return latency


def cpu_times(pid):
    return {task.name: int((task / "schedstat").read_text().split()[0])
            for task in Path(f"/proc/{pid}/task").iterdir()}


def measure(binary, arguments, log, corpus, requests=REQUESTS, cpu=0, port_suffix=(), concurrency=1):
    labels = corpus["groups"]["mixed"]
    with server(binary, arguments, log, cpu, port_suffix) as (port, pid):
        for label in labels:
            exchange(port, label, corpus)
        time.sleep(1.1)
        before = cpu_times(pid)
        start = time.perf_counter_ns()
        if concurrency == 1:
            latencies = [exchange(port, labels[i % len(labels)], corpus) for i in range(requests)]
        else:
            with ThreadPoolExecutor(max_workers=concurrency) as pool:
                latencies = list(pool.map(lambda label: exchange(port, label, corpus),
                                          (labels[i % len(labels)] for i in range(requests))))
        wall = time.perf_counter_ns() - start
        after = cpu_times(pid)
        assert before.keys() == after.keys(), (before, after)
        peak = next(line.split()[1] for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                    if line.startswith("VmHWM:"))
    return {"cpu_ns": sum(after[tid] - before[tid] for tid in before), "peak_kib": int(peak), "wall_ns": wall,
            "p95_ns": sorted(latencies)[math.ceil(requests * .95) - 1], "latency_ns": latencies}


def upper_interval(values):
    generator = random.Random(1771501)
    distribution = sorted(median(generator.choices(values, k=len(values))) for _ in range(20000))
    return [distribution[499], distribution[19499]]


def decision(bounds, threshold):
    return "PASS" if bounds[1] <= threshold else "FAIL" if bounds[0] > threshold else "UNRESOLVED"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("approved", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    siblings = Path("/sys/devices/system/cpu/cpu0/topology/thread_siblings_list").read_text().strip()
    assert 2 not in {cpu for group in siblings.split(",")
                    for cpu in range(int(group.split("-")[0]), int(group.split("-")[-1]) + 1)}, siblings
    assert {0, 2} <= os.sched_getaffinity(0)
    os.sched_setaffinity(0, {2})
    corpus_path = ROOT / "target/native-v177/r177-s10-exploration.json"
    corpus = json.loads(corpus_path.read_bytes())
    release = json.loads((ROOT / "dist/pyrustc-v177-linux-x86_64.manifest.json").read_bytes())
    binaries = {"v177": args.approved.resolve(), "v178": args.candidate.resolve()}
    hashes = {key: hash_file(path) for key, path in binaries.items()}
    assert hashes["v177"] == release["profiles"]["fastapi-native"]
    rng = random.Random(17715)
    arms = tuple(binaries)
    orders = [arms if rng.randrange(2) == 0 else arms[::-1] for _ in range(PAIRS)]
    contract = {"elf": hashes, "corpus": hash_file(corpus_path), "groups": corpus["groups"]["mixed"],
                "requests": REQUESTS, "pairs": PAIRS, "orders": orders, "cpus": [0, 2], "stack_mib": 8,
                "kernel": os.uname().release, "network": "loopback", "benchmark_script": hash_file(Path(__file__)),
                "minimum_cpu_ns": MINIMUM_CPU_NS, "cpu_relative_max": 1.05, "rss_relative_max": 1.10}
    protocol = args.out / "protocol.json"
    protocol.write_text(json.dumps(contract, indent=2) + "\n")
    rows = []
    raw = args.out / "samples.jsonl"
    for index, order in enumerate(orders):
        pair = {}
        for arm in order:
            log = args.out / f"pair-{index + 1:02d}-{arm}.log"
            pair[arm] = measure(binaries[arm], ["native"] if arm == "v177" else [], log, corpus)
        rows.append(pair)
        with raw.open("a") as result:
            result.write(json.dumps(pair, separators=(",", ":")) + "\n")
        if (index + 1) % 5 == 0:
            print(f"{index + 1}/{PAIRS} V177/V178 service pairs", flush=True)
    cpu = upper_interval([pair["v178"]["cpu_ns"] / pair["v177"]["cpu_ns"] for pair in rows])
    rss = upper_interval([pair["v178"]["peak_kib"] / pair["v177"]["peak_kib"] for pair in rows])
    short = [{"pair": i + 1, "arm": arm, "cpu_ns": row["cpu_ns"]}
             for i, pair in enumerate(rows) for arm, row in pair.items() if row["cpu_ns"] < MINIMUM_CPU_NS]
    result = {"protocol_sha256": hash_file(protocol), "samples_sha256": hash_file(raw),
              "cpu": {"interval": cpu, "verdict": "UNRESOLVED" if short else decision(cpu, 1.05)},
              "rss": {"interval": rss, "verdict": decision(rss, 1.10)}, "short_samples": short,
              "median": {arm: {
                  "cpu_ms_per_request": median(pair[arm]["cpu_ns"] / REQUESTS / 1e6 for pair in rows),
                  "peak_kib": median(pair[arm]["peak_kib"] for pair in rows),
                  "requests_per_second": median(REQUESTS * 1e9 / pair[arm]["wall_ns"] for pair in rows),
                  "p95_ms": median(pair[arm]["p95_ns"] / 1e6 for pair in rows),
              } for arm in arms}}
    (args.out / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
