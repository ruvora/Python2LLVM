"""Exercise the separate native ELF and matching original app over loopback."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing, contextmanager
from hashlib import file_digest, sha256
import http.client
import json
import math
import os
from pathlib import Path
import random
import resource
import socket
import struct
import subprocess
import sys
import time
from statistics import median

stage = Path(sys.argv[1])
prefix = os.environ.get("PYRUSTC_PROFILE_REVISION", "r177-s12")
evidence = os.environ.get("PYRUSTC_PROFILE_EVIDENCE", prefix)
native = stage / os.environ.get("PYRUSTC_PROFILE_BINARY", f"{prefix}-native-profile")
hybrid = stage / "r177-s10-native"
rust = stage / "r177-s10-rust-reference"
original_server = Path(__file__).resolve().parent.parent / "benchmarks/web/serve-cpython.py"
probe = stage / f"{prefix}-short-write.so"
prior = json.loads((stage / "r177-s10-exploration.json").read_bytes())
confirm = sys.argv[2:] == ["--confirm"]
benchmark = confirm or sys.argv[2:] == ["--benchmark"]
assert sorted(os.listdir("/sys/class/net")) == ["lo"]


def sha(path):
    with path.open("rb") as file:
        return file_digest(file, "sha256").hexdigest()


def stack_limit():
    resource.setrlimit(resource.RLIMIT_STACK, (8 * 1024 * 1024,) * 2)
    if benchmark:
        os.sched_setaffinity(0, {0})


def request(port, path, body=None):
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=8)) as client:
        headers = {"Host": "reference.local", "Connection": "close"}
        if body is not None:
            headers["Content-Type"] = "application/json"
            body = body.encode()
        client.request("GET" if body is None else "POST", path, body, headers)
        rsp = client.getresponse()
        return rsp.status, rsp.getheader("content-type"), rsp.getheader("x-reference-framework"), rsp.read()


def allow_header(port, path):
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=8)) as client:
        client.request("GET", path)
        response = client.getresponse()
        response.read()
        return response.getheader("allow")


@contextmanager
def server(kind, label, preload=False, abort=False, allocation_failure=False):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    args = {
        "native": [native, "native", str(port)],
        "hybrid": [hybrid, str(port), "127.0.0.1", "0", "native-reference"],
        "cpython": [sys.executable, original_server, "fastapi", str(port), "127.0.0.1"],
        "rust": [rust, "fastapi", str(port), "127.0.0.1"],
    }[kind]
    env = dict(os.environ, LANG="C.UTF-8", PYRUSTC_TRACE_NATIVE_PROFILE="1")
    if kind == "cpython" and label == "original":
        env["PYRUSTC_TRACE_ORIGINAL_STATE"] = "1"
    if preload:
        env["LD_PRELOAD"] = str(probe)
    if abort:
        env["PYRUSTC_PROBE_ABORT_STREAM"] = "1"
    if allocation_failure:
        env["PYRUSTC_FAIL_HTTP_ALLOCATION"] = "1"
    log = stage / f"{evidence}-{label}.log"
    with log.open("wb") as file:
        process = subprocess.Popen(args, env=env, stdout=file, stderr=file, preexec_fn=stack_limit)
        try:
            for _ in range(750):
                try:
                    assert request(port, "/health")[0] == 200
                    break
                except ConnectionRefusedError:
                    assert process.poll() is None, log
                    time.sleep(.04)
            else:
                raise RuntimeError(f"{kind} startup timed out")
            yield port, process.pid, log
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
    assert process.returncode in ((0, -15) if kind in ("cpython", "rust") else (0,)), log


def diagnostic(log):
    state, audit, wire = None, None, None
    for line in log.read_text().splitlines():
        if line.startswith("pyrustc_native_initialization "):
            _, proof, data = line.split(" ", 2)
            assert proof == json.loads((stage / f"{prefix}-profile-contract.json").read_bytes())["init_proof"]
            state = json.loads(data)
        if line.startswith("pyrustc_native_streams "):
            audit = json.loads(line.split(" ", 1)[1])
        if line.startswith("pyrustc_short_write_probe "):
            wire = [int(value) for value in line.split()[1:]]
    assert state is not None and audit is not None, log
    return {"state": state, "streams": audit, "wire": wire}


def descriptors(pid):
    return len(os.listdir(f"/proc/{pid}/fd"))


def rss(pid):
    with open(f"/proc/{pid}/status") as status:
        fields = {key: value for key, _, value in (line.partition(":") for line in status)}
    return {key: int(fields[key].split()[0]) for key in ("VmRSS", "VmHWM")}

if sys.argv[2:] == ["--allocation-failure"]:
    with server("native", "allocation", allocation_failure=True) as (port, pid, log):
        time.sleep(.1)
        initial = descriptors(pid)
        try:
            request(port, "/stream")
        except (http.client.IncompleteRead, http.client.RemoteDisconnected, ConnectionResetError):
            pass
        else:
            raise AssertionError("failed allocation did not terminate the stream")
        assert request(port, "/health")[0] == 200
        assert request(port, "/stream")[3] == b"first\nsecond\nthird\n"
        time.sleep(.2)
        final = descriptors(pid)
        assert initial == final, (initial, final)
    failure = diagnostic(log)
    assert failure["streams"] == dict(opened=2, parent_dropped=2, child_dropped=2, child_exhausted=1), failure
    assert failure["state"]["events"].count("stream:closed") == 1, failure
    failure.update(descriptors=[initial, final], sha256=sha(native))
    (stage / f"{evidence}-allocation-failure.json").write_text(json.dumps(failure, indent=2) + "\n")
    print(json.dumps(failure))
    raise SystemExit(0)


if benchmark:
    siblings = Path("/sys/devices/system/cpu/cpu0/topology/thread_siblings_list").read_text().strip()
    assert 2 not in {cpu for group in siblings.split(",")
                    for cpu in range(int(group.split("-")[0]), int(group.split("-")[-1]) + 1)}
    os.sched_setaffinity(0, {2})
    labels = prior["groups"]["mixed"]
    count = 12288 if confirm else 192

    def cpu(pid):
        return {p.name: int((p / "schedstat").read_text().split()[0])
                for p in Path(f"/proc/{pid}/task").iterdir()}

    def exchange(port, label):
        case = prior["cases"][label]
        started = time.perf_counter_ns()
        status, mime, framework, body = request(port, case["path"], case["body"])
        elapsed = time.perf_counter_ns() - started
        assert dict(status=status, content_type=mime, framework=framework,
                    body_sha256=sha256(body).hexdigest()) == prior["oracle"][label]
        return elapsed

    runs = []
    arms = ("native", "rust") if confirm else ("native", "rust", "cpython")
    repetitions = 30 if confirm else 3
    ordering = random.Random(17715)
    order = [(arms if ordering.randrange(2) == 0 else arms[::-1]) if confirm else
             (arms[repeat:] + arms[:repeat]) for repeat in range(repetitions)]
    hashes = dict(native_sha256=sha(native), rust_sha256=sha(rust))
    output = stage / (f"{evidence}-paired-performance.json" if confirm else f"{evidence}-profile-performance.json")
    contract = dict(workload="fixed S09 mix", pairs=repetitions, requests_per_run=count, order=order,
                    cpus=[0, 2], stack_mib=8, **hashes)
    if confirm:
        contract.update(minimum_cpu_ns=10**9, resamples=20000, bootstrap_seed=1771501,
                        cpu_efficiency_minimum=.90, rss_ratio_maximum=1.20)
        (stage / f"{evidence}-paired-contract.json").write_text(json.dumps(contract, indent=2) + "\n")
    for repeat, schedule in enumerate(order):
        for arm in schedule:
            with server(arm, f"bench-{repeat}-{arm}") as (port, pid, _):
                for label in labels:
                    exchange(port, label)
                time.sleep(1.1)
                before = cpu(pid)
                started = time.perf_counter_ns()
                samples = [exchange(port, labels[i % len(labels)]) for i in range(count)]
                wall = time.perf_counter_ns() - started
                after = cpu(pid)
                assert before.keys() == after.keys(), (arm, before, after)
                runs.append(dict(arm=arm, repetition=repeat, cpu_ns=sum(after[t] - n for t, n in before.items()),
                                 wall_ns=wall, requests=count, peak_kib=rss(pid)["VmHWM"],
                                 p95_ns=sorted(samples)[math.ceil(count * .95) - 1], latency_ns=samples))
        if confirm:
            output.write_text(json.dumps(dict(contract=contract, runs=runs), separators=(",", ":")) + "\n")
            if (repeat + 1) % 5 == 0:
                print(f"paired comparisons {repeat+1}/{repetitions}", flush=True)
    result = dict(contract=contract, runs=runs)
    if confirm:
        def interval(values):
            rng = random.Random(contract["bootstrap_seed"])
            draws = sorted(median(rng.choices(values, k=len(values))) for _ in range(contract["resamples"]))
            return [draws[499], draws[19499]]

        cpu_ratios, rss_ratios = [], []
        for repeat in range(repetitions):
            pair = {row["arm"]: row for row in runs if row["repetition"] == repeat}
            cpu_ratios.append(pair["rust"]["cpu_ns"] / pair["native"]["cpu_ns"])
            rss_ratios.append(pair["native"]["peak_kib"] / pair["rust"]["peak_kib"])
        cpu_bounds, rss_bounds = interval(cpu_ratios), interval(rss_ratios)
        short = [dict(arm=row["arm"], repetition=row["repetition"], cpu_ns=row["cpu_ns"])
                 for row in runs if row["cpu_ns"] < contract["minimum_cpu_ns"]]
        result["decision"] = dict(
            cpu_median=median(cpu_ratios), cpu_interval=cpu_bounds, rss_median=median(rss_ratios), rss_interval=rss_bounds,
            cpu="UNRESOLVED" if short else "PASS" if cpu_bounds[0] >= .90 else "FAIL" if cpu_bounds[1] < .90 else "UNRESOLVED",
            rss="PASS" if rss_bounds[1] <= 1.20 else "FAIL" if rss_bounds[0] > 1.20 else "UNRESOLVED",
            short_samples=short,
        )
        print(json.dumps(result["decision"]), flush=True)
    output.write_text(json.dumps(result, separators=(",", ":")) + "\n")
    for arm in arms:
        rows = [row for row in runs if row["arm"] == arm]
        print(arm, json.dumps(dict(cpu_ms=median(row["cpu_ns"] / count / 1e6 for row in rows),
                                   per_second=median(count * 1e9 / row["wall_ns"] for row in rows),
                                   p95_ms=median(row["p95_ns"] / 1e6 for row in rows),
                                   peak_mib=median(row["peak_kib"] / 1024 for row in rows))))
    raise SystemExit(0)

if len(sys.argv) > 2 and sys.argv[2] == "--memory":
    runs = []
    fixture = prior["cases"]["decimal_string"]
    for repeat, arms in enumerate((("hybrid", "native"), ("native", "hybrid"))):
        for arm in arms:
            with server(arm, f"memory-{repeat}-{arm}") as (port, pid, _):
                ready = rss(pid)
                for _ in range(64):
                    assert request(port, fixture["path"], fixture["body"])[0] == 200
                time.sleep(1.4)
                runs.append(dict(arm=arm, repetition=repeat, ready=ready, idle=rss(pid)))
    result = dict(runs=runs, native_sha256=sha(native), hybrid_sha256=sha(hybrid))
    (stage / f"{prefix}-profile-memory.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))
    raise SystemExit(0)

with server("cpython", "original") as (original, _, original_log):
    with server("native", "parity") as (port, _, log):
        for path in ("/health", "/stream"):
            assert request(port, path) == request(original, path), path
        matches, rejected = [], []
        for name, case in prior["cases"].items():
            expected = request(original, case["path"], case["body"])
            actual = request(port, case["path"], case["body"])
            if case["native"] or (prefix == "r177-s13" and name in {"empty_name", "invalid_syntax"}):
                assert actual == expected, (name, actual, expected)
                matches.append(name)
            else:
                assert actual[0] == 501 and json.loads(actual[3])["reason"], (name, actual)
                rejected.append(name)
        assert request(port, "/lifetime")[0] == 501
        if prefix == "r177-s13":
            for label, path, body in (
                ("normal_404", "/not-found", None),
                ("normal_405", "/v1/items/7", None),
                ("missing_body_422", "/v1/items/7", ""),
                ("array_trailing_422", "/v1/items/7", '["e한",]'),
            ):
                assert request(port, path, body) == request(original, path, body), label
                matches.append(label)
            assert allow_header(port, "/v1/items/7") == allow_header(original, "/v1/items/7") == "POST"
    native_trace = diagnostic(log)

original_state, = [json.loads(line.split(" ", 1)[1]) for line in original_log.read_text().splitlines()
                   if line.startswith("pyrustc_original_lifecycle ")]
assert native_trace["state"] == original_state, (native_trace, original_state)
assert native_trace["streams"] == dict(opened=1, parent_dropped=1, child_dropped=1, child_exhausted=1)

with server("native", "partial", preload=True) as (port, pid, log):
    fixture = prior["cases"]["decimal_string"]
    payload = fixture["body"].encode()
    head = (f'POST {fixture["path"]} HTTP/1.1\r\nHost: reference.local\r\n'
            f'Connection: close\r\nContent-Type: application/json\r\nContent-Length: {len(payload)}\r\n\r\n').encode()
    time.sleep(.1)
    initial = descriptors(pid)
    with socket.create_connection(("127.0.0.1", port), timeout=5) as slow:
        slow.sendall(head + payload[:8])
        with ThreadPoolExecutor(max_workers=8) as pool:
            chunked = list(pool.map(lambda _: request(port, "/stream"), range(8)))
        assert all(row == (200, "text/plain; charset=utf-8", "fastapi", b"first\nsecond\nthird\n") for row in chunked)
        slow.sendall(payload[8:])
        response = http.client.HTTPResponse(slow)
        response.begin()
        assert response.status == 200
        assert json.loads(response.read())["price"] == "12.34"
        response.close()
    body_disconnects = 0
    if prefix == "r177-s13":
        with ExitStack() as clients:
            for _ in range(4):
                pending = clients.enter_context(socket.create_connection(("127.0.0.1", port), timeout=5))
                pending.sendall(head + payload[:8])
                pending.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                body_disconnects += 1
            assert request(port, "/health")[0] == 200
            for _ in range(50):
                if descriptors(pid) >= initial + body_disconnects:
                    break
                time.sleep(.02)
            else:
                raise AssertionError("slow readers were not active before reset")
    time.sleep(.2)
    final = descriptors(pid)
    assert final == initial, (initial, final)
partial = diagnostic(log)
assert partial["wire"][0] > 0 and partial["wire"][1] == 0, partial
assert partial["streams"] == dict(opened=8, parent_dropped=8, child_dropped=8, child_exhausted=8), partial
partial["descriptors"] = [initial, final]
partial["body_disconnects"] = body_disconnects

with server("native", "cancel", preload=True, abort=True) as (port, pid, log):
    time.sleep(.1)
    initial = descriptors(pid)
    try:
        request(port, "/stream")
    except (http.client.IncompleteRead, http.client.RemoteDisconnected, ConnectionResetError):
        pass
    else:
        raise AssertionError("cancel probe did not terminate the stream response")
    assert request(port, "/health")[0] == 200
    assert request(port, "/stream")[3] == b"first\nsecond\nthird\n"
    time.sleep(.2)
    final = descriptors(pid)
    assert initial == final, (initial, final)
cancel = diagnostic(log)
assert cancel["wire"][1] == 1, cancel
assert cancel["streams"] == dict(opened=2, parent_dropped=2, child_dropped=2, child_exhausted=1), cancel
assert cancel["state"]["events"].count("stream:closed") == 2, cancel
cancel["descriptors"] = [initial, final]

result = dict(
    supported_tcp=["health", "stream", *matches], explicit_outside_scope=[*rejected, "lifetime"],
    lifecycle=native_trace, partial=partial, cancel=cancel, stack_mib=8, sha256=sha(native),
    transport_probe_sha256=sha(probe),
)
(stage / f"{evidence}-profile-validation.json").write_text(json.dumps(result, indent=2) + "\n")
print(json.dumps(result))
