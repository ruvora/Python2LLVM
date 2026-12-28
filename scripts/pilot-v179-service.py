"""Collect a1 service load calibration. Never emits an official gate verdict."""

from argparse import ArgumentParser
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from ctypes import CDLL, POINTER, byref, c_int
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import resource
import runpy
import socket
import struct
import subprocess
import sys
import time
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
Q = runpy.run_path(str(SCRIPTS / "qualify-v179-a1.py"))
V178 = ROOT / "target/native-v178"
FIXTURE = V178 / "r178-s07"
READ = Q["READ"]
JSON_HEADER = Q["JSON_HEADERS"]
ONE = Q["reserve"](b'{"sku":"notebook","units":1}')
TWO = Q["RESERVE_TWO"]
CONFLICT = Q["reserve"](b'{"sku":"notebook","units":8192}')
INVALID = Q["MIX_B"]["validation"]
PROCESS_CPU_CLOCK = CDLL("libc.so.6").clock_getcpuclockid
PROCESS_CPU_CLOCK.argtypes = (c_int, POINTER(c_int))
PROCESS_CPU_CLOCK.restype = c_int


def process_cpu_clock(pid):
    clock_id = c_int()
    error = PROCESS_CPU_CLOCK(pid, byref(clock_id))
    if error:
        raise OSError(error, os.strerror(error))
    return clock_id.value


@contextmanager
def server(command, arm, log, cpu):
    def pin():
        os.sched_setaffinity(0, {cpu})
        resource.setrlimit(resource.RLIMIT_STACK, (8 * 1024 * 1024,) * 2)

    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    with log.open("wb") as sink, subprocess.Popen(
        [*command, str(port)], stdout=sink, stderr=sink, preexec_fn=pin
    ) as process:
        try:
            deadline = time.monotonic() + 8
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=1):
                        break
                except ConnectionRefusedError:
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f"service did not start: {log}") from None
                    time.sleep(0.02)
            yield port, process.pid
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
    allowed = (0, -15) if arm == "cpython" else (0,)
    assert process.returncode in allowed, (process.returncode, log)


def arm_server(arm, gate, options, out, cpu):
    stock = gate in ("APP05", "APP06", "APP07")
    if stock:
        fixture = options["stock"]
        if arm == "native":
            command = [str((fixture / "native").resolve())]
        elif arm == "cpython":
            command = [sys.executable, "-u", str(SCRIPTS / "verify-v178-http-a3-stock.py"),
                       "--serve", str((fixture / "stock_reservation").resolve())]
        else:
            command = [str(options["rust"].resolve() / "a7b")]
    else:
        binary = options["native"] / "a7a/app" if arm == "native" else options["rust"] / "a7a"
        if gate == "APP08" and arm == "cpython":
            command = [sys.executable, "-u", str(SCRIPTS / "qualify-v179-a1.py"), "--serve-delayed"]
        else:
            command = Q["command"](arm, "a7a", binary)
    return server(command, arm, out, cpu)


def status_and_body(port, item, due):
    method, path, body, headers = item
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request(method, path, body=body, headers={"Connection": "close", **headers})
        response = client.getresponse()
        first = response.read(1)
        first_time = time.perf_counter_ns()
        raw = first + response.read()
        finished = time.perf_counter_ns()
        observed = {"status": response.status, "body_hex": raw.hex(), "headers": {
            key: response.getheader(key) for key in ("Content-Type", "Allow", "x-reference-framework")
        }}
        if path == "/protected":
            observed["challenge"] = response.getheader("WWW-Authenticate")
        return observed, first_time - due, finished - due


def comparable(response, case, expected):
    if case == Q["STREAM_GET"]:
        return (response["status"] == 200 and response["body_hex"] == b"first\nsecond\nthird\n".hex()
                and response["headers"]["Content-Type"] == "text/plain; charset=utf-8"
                and response["headers"]["x-reference-framework"] == "fastapi")
    if case[1] == "/protected" and "challenge" in expected:
        return {"status": response["status"], "challenge": response["challenge"],
                "type": response["headers"]["Content-Type"], "middleware": response["headers"]["x-reference-framework"],
                "body": bytes.fromhex(response["body_hex"]).decode()} == expected
    if case[1] == "/protected":
        assert response["challenge"] is None
        response = {key: value for key, value in response.items() if key != "challenge"}
    return Q["contract"](response) == expected


def stock_reply(response, case, initial, error_fixture):
    status = response["status"]
    body = json.loads(bytes.fromhex(response["body_hex"]))
    if response["headers"]["Content-Type"] != "application/json":
        return None
    if case == READ and status == 200:
        if body.get("sku") == "notebook" and 0 <= body.get("available", -1) <= initial:
            return ("read", body["available"])
    if case in (ONE, TWO) and status == 201:
        qty = 1 if case == ONE else 2
        remaining = body.get("remaining", -1)
        if body == {"sku": "notebook", "reserved": qty, "remaining": remaining, "visits": [1, 1, 2]} and 0 <= remaining < initial:
            return ("reserved", remaining)
    if case in (CONFLICT, TWO) and status == 409 and body == {"detail": "insufficient stock"}:
        return ("depleted" if case == TWO else "conflict", None)
    if case == INVALID and Q["contract"](response) == error_fixture:
        return ("invalid", None)
    return None


def summarize(values):
    if not values:
        return None
    order = sorted(values)
    return {f"p{q}_ns": order[math.ceil(len(order) * q / 100) - 1] for q in (50, 95, 99)}


def workload(gate, wire):
    if gate == "APP01":
        return list(Q["NORMAL"].values()), [wire[gate][key] for key in Q["NORMAL"]]
    if gate == "APP02":
        return list(Q["APP02"].values()), [wire[gate][key] for key in Q["APP02"]]
    if gate == "APP03":
        return [Q["authorize"](token) for _, token in Q["AUTH"]["CASES"]], [
            wire[gate][name] for name, _ in Q["AUTH"]["CASES"]]
    if gate == "APP04":
        return [Q["STREAM_GET"]], [None]
    if gate == "APP05":
        return [READ, ONE], []
    if gate == "APP06":
        return [TWO], []
    if gate == "APP07":
        return [READ, ONE, CONFLICT, INVALID], []
    if gate == "APP09":
        return Q["MIX_A"], wire[gate]
    raise KeyError(gate)


def measure(arm, gate, arm_data, wire, condition, out, cpu, *, retain_requests=False):
    if gate == "APP08":
        return measure_cancel(arm, arm_data, wire, condition, out, cpu, retain_requests=retain_requests)
    payloads, oracle = workload(gate, wire)
    stock = not oracle
    initial = arm_data["initial"]
    if stock:
        assert initial
    env = {"PYR_A7B_BENCHMARK_INITIAL": str(initial)} if stock else {}
    n, workers, rate = condition
    with patch.dict(os.environ, env), arm_server(arm, gate, arm_data, out, cpu) as (port, pid):
        if stock:
            Q["stock_state"](port, initial)
        else:
            for offset, case in enumerate(payloads):
                observed, *_ = status_and_body(port, case, time.perf_counter_ns())
                assert comparable(observed, case, oracle[offset]), (gate, observed)
        # A Sync FastAPI route can create or retire workers during the batch.
        # The service process clock includes those threads' CPU time.
        cpu_clock = process_cpu_clock(pid)
        before = time.clock_gettime_ns(cpu_clock)
        started = time.perf_counter_ns()

        def run(index, due=None):
            if due is None:
                due = time.perf_counter_ns()
            cycle_index = index % len(payloads)
            case = payloads[cycle_index]
            try:
                reply, first, elapsed = status_and_body(port, case, due)
            except TimeoutError:
                return {"outcome": "timeout"}
            except (OSError, ValueError) as error:
                return {"outcome": type(error).__name__}
            result = {"status": reply["status"], "latency_ns": elapsed, "first_byte_ns": first,
                      "type": f"{case[0]} {case[1]} {reply['status']}"}
            if stock:
                observed = stock_reply(reply, case, initial, wire["APP07"]["validation"])
                if observed is not None:
                    result["operation"], result["remaining"] = observed
                    result["outcome"] = "valid"
                else:
                    result["outcome"] = "mismatch"
            else:
                result["outcome"] = "valid" if comparable(reply, case, oracle[cycle_index]) else "mismatch"
            return result

        with ThreadPoolExecutor(max_workers=workers) as pool:
            if rate is None:
                results = list(pool.map(run, range(n)))
            else:
                pending = []
                for index in range(n):
                    due = started + index * 1_000_000_000 // rate
                    remaining = due - time.perf_counter_ns()
                    if remaining > 0:
                        time.sleep(remaining / 1_000_000_000)
                    pending.append(pool.submit(run, index, due))
                results = [future.result() for future in pending]
        wall = time.perf_counter_ns() - started
        after = time.clock_gettime_ns(cpu_clock)
        rss = int(next(line.split()[1] for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                       if line.startswith("VmHWM:")))
        stock_summary = None
        if stock:
            reserved = sorted((row["remaining"] for row in results if row.get("operation") == "reserved"), reverse=True)
            decrement = 2 if gate == "APP06" else 1
            final = initial - decrement * len(reserved)
            assert reserved == list(range(initial - decrement, final - 1, -decrement)), (gate, reserved)
            if gate == "APP06":
                assert len(reserved) == min(n, initial // decrement)
                assert sum(row.get("operation") == "depleted" for row in results) == n - len(reserved)
            Q["stock_state"](port, final)
            stock_summary = {"initial": initial, "final": final, "reservations": len(reserved)}
    accepted = [row for row in results if row["outcome"] == "valid"]
    type_stats = {kind: summarize([row["latency_ns"] for row in accepted if row["type"] == kind])
                  for kind in sorted({row["type"] for row in accepted})}
    summary = {"arm": arm, "workload": gate, "requests": n, "rate": rate, "workers": workers,
            "wall_ns": wall, "cpu_ns": after - before,
            "rss_kib": rss, "valid": len(accepted), "outcomes": Counter(row["outcome"] for row in results),
            "statuses": Counter(row["status"] for row in accepted), "stock": stock_summary,
            "throughput_rps": len(accepted) * 1_000_000_000 / wall,
            "latency": summarize([row["latency_ns"] for row in accepted]), "by_type": type_stats,
            "stream_first_byte": summarize([row["first_byte_ns"] for row in accepted if row["type"] == "GET /stream 200"])}
    if retain_requests:
        summary["request_samples"] = results
    return summary


def cancel_cohort(port, count, rate, expected, pool):
    with socket.create_connection(("127.0.0.1", port), timeout=4) as held:
        held.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        held.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        with held.makefile("rb") as reader:
            status, headers = Q["STREAM"]["read_head"](reader)
            assert status == 200 and headers["transfer-encoding"] == ["chunked"]
            size = int(reader.readline().strip(), 16)
            assert reader.read(size) == b"first\n" and reader.read(2) == b"\r\n"
        started = time.perf_counter_ns()

        def independent(due=None):
            due = time.perf_counter_ns() if due is None else due
            response, _, latency = status_and_body(port, Q["HEALTH"], due)
            assert response == expected
            return latency

        if rate is None:
            results = list(pool.map(lambda _: independent(), range(count)))
        else:
            pending = []
            for index in range(count):
                due = started + index * 1_000_000_000 // rate
                delay = due - time.perf_counter_ns()
                if delay > 0:
                    time.sleep(delay / 1_000_000_000)
                pending.append(pool.submit(independent, due))
            results = [item.result() for item in pending]
        wall = time.perf_counter_ns() - started
        assert wall < 300_000_000, "health cohort exceeded the held-chunk window"
    return results, wall


def measure_cancel(arm, options, wire, condition, out, cpu, *, retain_requests=False):
    n, workers, rate = condition
    assert n % 16 == 0, "APP08 uses exactly one cancellation per 16 completed requests"
    expected = wire["APP08"]["output"]["concurrent_health"]
    with patch.dict(os.environ, PYR_HTTP_A4_HOLD_MS="300", PYR_V179_STREAM_HOLD_MS="300"), arm_server(
        arm, "APP08", options, out, cpu
    ) as (port, pid):
        assert Q["REQUEST"](port, Q["HEALTH"]) == expected
        clock = process_cpu_clock(pid)
        before = time.clock_gettime_ns(clock)
        with ThreadPoolExecutor(max_workers=workers) as pool:
            cohorts = [cancel_cohort(port, 16, rate, expected, pool) for _ in range(n // 16)]
        results = [latency for class_results, _ in cohorts for latency in class_results]
        wall = sum(duration for _, duration in cohorts)
        assert Q["REQUEST"](port, Q["HEALTH"]) == expected
        cpu_ns = time.clock_gettime_ns(clock) - before
        rss = int(next(line.split()[1] for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                       if line.startswith("VmHWM:")))
    summary = {"arm": arm, "workload": "APP08", "requests": n, "rate": rate, "workers": workers,
            "wall_ns": wall, "cpu_ns": cpu_ns, "rss_kib": rss, "valid": len(results),
            "outcomes": {"valid": len(results)}, "statuses": {200: len(results)}, "intentional_cancels": len(cohorts),
            "throughput_rps": len(results) * 1_000_000_000 / wall, "latency": summarize(results)}
    if retain_requests:
        summary["request_samples"] = results
    return summary


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("qualification", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cpu", type=int, default=4)
    all_gates = [f"APP{index:02d}" for index in range(1, 10)]
    parser.add_argument("--gates", choices=all_gates, nargs="+", default=all_gates)
    args = parser.parse_args()
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    assert os.sched_getaffinity(0) == {args.cpu, args.cpu + 2}
    os.sched_setaffinity(0, {args.cpu + 2})
    receipt = json.loads((args.qualification / "qualification.json").read_bytes())
    assert all(verdict == "MATCH" for pair in receipt["verdicts"].values() for verdict in pair.values())
    wire = json.loads((args.qualification / "cpython-wire.json").read_bytes())
    assert Q["sha"](args.qualification / "cpython-wire.json") == receipt["wire"]["cpython"]
    for app in ("a7a", "a7b"):
        assert Q["sha"](args.native / app / "app") == receipt["elf"]["native"][app]
        assert Q["sha"](args.rust / app) == receipt["elf"]["rust"][app]
    args.out.mkdir()
    paths = {"APP05": "stock-g03-compact", "APP06": "stock-g03-compact", "APP07": "stock-g07-compact"}
    profiles = {}
    for gate, directory in paths.items():
        fixture = FIXTURE / directory
        metadata = json.loads((fixture / "build.json").read_bytes())
        assert Q["sha"](fixture / "native") == metadata["elf"]["native"]
        assert all(Q["sha"](fixture / "stock_reservation" / name) == value for name, value in metadata["sources"].items())
        profiles[gate] = {"fixture": str(fixture.relative_to(ROOT)), "metadata": Q["sha"](fixture / "build.json"),
                          "native": metadata["elf"]["native"], "initial_stock": metadata["initial_stock"]}
    gates = args.gates
    arms = ["cpython", "native", "rust"]
    conditions = [(96, 16, 128), (96, 16, 512), (384, 1, None), (384, 4, None), (384, 16, None)]
    cancellation = [(16, workers, rate) for _, workers, rate in conditions]
    Q["dump"](args.out / "protocol.json", {"purpose": "rate calibration only", "conditions": conditions,
                                          "app08_conditions": cancellation, "gates": gates, "arms": arms,
                                          "cpus": [args.cpu, args.cpu + 2],
                                          "stock_profiles": profiles,
                                          "qualification": Q["sha"](args.qualification / "qualification.json")})
    with (args.out / "samples.jsonl").open("x", encoding="utf-8") as results:
        for gate in gates:
            index = all_gates.index(gate)
            arm_data = {"native": args.native, "rust": args.rust,
                        "stock": FIXTURE / paths[gate] if gate in paths else None,
                        "initial": profiles.get(gate, {}).get("initial_stock")}
            for phase, condition in enumerate(cancellation if gate == "APP08" else conditions):
                start = (index + phase) % len(arms)
                for arm in arms[start:] + arms[:start]:
                    sample = measure(arm, gate, arm_data, wire, condition, args.out / f"{gate}-{phase}-{arm}.log", args.cpu)
                    results.write(json.dumps(sample, separators=(",", ":")) + "\n")
                    results.flush()
            print(f"{gate} load calibration complete", flush=True)


if __name__ == "__main__":
    main()
