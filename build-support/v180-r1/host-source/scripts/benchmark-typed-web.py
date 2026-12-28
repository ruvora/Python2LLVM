"""Compare typed pyrustc, SDK Rust, and direct Hyper on the same HTTP workloads."""

import argparse
from datetime import datetime, timezone
import json
from math import isfinite
from pathlib import Path
import platform
import runpy
import statistics
import time
from uuid import uuid4


HOST = runpy.run_path(str(Path(__file__).with_name("benchmark-web.py")))
docker, inspect, bind, process_memory = (
    HOST[name] for name in ("docker", "inspect", "bind", "process_memory")
)
ROOT = Path(__file__).resolve().parents[1]
ASGI_APP = ROOT / "benchmarks/web/typed_reference_asgi.py"
WORKLOADS = ("health", "echo", "checksum")
PORT = 8080


def cpu_usage(container):
    stat = docker("exec", container, "/bin/cat", "/sys/fs/cgroup/cpu.stat").stdout
    return int(dict(line.split() for line in stat.splitlines())["usage_usec"])


def seals(image):
    output = docker("run", "--rm", "--network", "none", "--read-only", "--entrypoint", "/bin/cat",
                    image, "/app/SHA256SUMS")
    return {name: digest for digest, name in (line.split(maxsplit=1) for line in output.stdout.splitlines())}


def client(options, network, name, address, workload, concurrency, seconds):
    settings = ["--read-only", "--cpus", 2, "--network", network, "--name", name]
    if options.connection == "fresh":
        settings.extend(["--sysctl", "net.ipv4.ip_local_port_range=1024 65535"])
    try:
        output = docker(
            "run", "--rm", *settings,
            "--entrypoint", "/app/load", options.image,
            address, PORT, workload, concurrency, seconds, options.connection,
            timeout=seconds + 25,
        )
    finally:
        # On a client failure the server should not be left under load.
        docker("rm", "-f", name, check=False)
    value = json.loads(output.stdout)
    if value["validated_requests"] <= 0:
        raise RuntimeError(f"no verified responses for {workload}")
    return value


def ready(options, name, server, network, address):
    deadline = time.monotonic() + 30
    while True:
        try:
            client(options, network, name, address, "health", 1, 0.1)
            return
        except RuntimeError:
            if time.monotonic() >= deadline or not inspect("container", server)["State"]["Running"]:
                raise


def measure(options, network, token, engine, image, entry, arguments):
    server, visitor = f"{token}-{engine}", f"{token}-load"
    settings = ["--read-only", "--cpus", 1, "--network", network, "--name", server]
    if engine == "cpython":
        settings.extend(bind(ASGI_APP, "/parity/typed_reference_asgi.py"))
    started = time.monotonic()
    print(f"{engine} launching", flush=True)
    try:
        docker("run", "-d", *settings, "--entrypoint", entry, image, *arguments)
        address = inspect("container", server)["NetworkSettings"]["Networks"][network]["IPAddress"]
        ready(options, visitor, server, network, address)
        run = {
            "image": image, "entrypoint": entry, "arguments": arguments,
            "ready_seconds": time.monotonic() - started,
            "ready_process_memory": process_memory(server), "trials": [],
        }
        for repeat in range(1, options.repeats + 1):
            levels = options.concurrency if repeat % 2 else list(reversed(options.concurrency))
            cases = options.workload if repeat % 2 else list(reversed(options.workload))
            for concurrency in levels:
                for workload in cases:
                    cpu_before = cpu_usage(server)
                    trial = client(options, network, visitor, address, workload, concurrency, options.seconds)
                    trial["server_cpu_us_per_request"] = (cpu_usage(server) - cpu_before) / trial["validated_requests"]
                    trial["repeat"] = repeat
                    run["trials"].append(trial)
                    print(f"{engine}/{workload} c{concurrency} repeat {repeat}/{options.repeats}: "
                          f"{trial['requests_per_second']:.1f} req/s", flush=True)
        run["loaded_process_memory"] = process_memory(server)
        docker("stop", "--time", 10, server, timeout=20)
        state = inspect("container", server)["State"]
        run["exit_code"] = state["ExitCode"]
        if run["exit_code"] not in (0, 143) or state["OOMKilled"]:
            raise RuntimeError(f"{engine} failed shutdown with exit {run['exit_code']}")
        return run
    except Exception:
        logs = docker("logs", "--tail", 20, server, check=False)
        if logs.returncode == 0 and (logs.stdout or logs.stderr):
            print(logs.stdout + logs.stderr, flush=True)
        raise
    finally:
        docker("rm", "-f", server, check=False)


def summarize(runs):
    rows = []
    for engine, run in runs.items():
        cases = {}
        for trial in run["trials"]:
            cases.setdefault((trial["workload"], trial["concurrency"]), []).append(trial)
        for (workload, concurrency), trials in cases.items():
            rows.append({
                "implementation": engine, "workload": workload, "concurrency": concurrency,
                "validated_requests": sum(trial["validated_requests"] for trial in trials),
                "requests_per_second": statistics.median(trial["requests_per_second"] for trial in trials),
                "server_cpu_us_per_request": statistics.median(trial["server_cpu_us_per_request"] for trial in trials),
                "latency_ms": {p: statistics.median(trial["latency_ms"][p] for trial in trials)
                               for p in ("p50", "p95", "p99")},
            })
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", required=True)
    parser.add_argument("--baseline-image")
    parser.add_argument("--cpython-image")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--seconds", type=float, default=2)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--concurrency", type=int, nargs="+", default=[1, 16])
    parser.add_argument("--connection", choices=("keep-alive", "fresh"), default="keep-alive")
    parser.add_argument("--workload", choices=WORKLOADS, nargs="+", default=list(WORKLOADS))
    options = parser.parse_args()
    if (not isfinite(options.seconds) or options.seconds <= 0 or options.repeats <= 0
            or not all(1 <= n <= 256 for n in options.concurrency)
            or len(set(options.concurrency)) != len(options.concurrency)
            or len(set(options.workload)) != len(options.workload)):
        parser.error("use positive trial budgets and distinct workloads/concurrency levels")
    engines = {
        "rust-hyper": (options.image, "/app/rust-server", ["hyper"]),
        "rust-sdk": (options.image, "/app/rust-server", ["sdk"]),
        "pyrustc": (options.image, "/app/typed-server", []),
    }
    if options.baseline_image:
        engines["pyrustc-before"] = (options.baseline_image, "/app/typed-server", [])
    if options.cpython_image:
        engines["cpython"] = (options.cpython_image, "/usr/local/bin/python", [
            "-B", "-m", "uvicorn", "typed_reference_asgi:app", "--app-dir", "/parity",
            "--host", "0.0.0.0", "--port", str(PORT), "--workers", "1", "--http", "h11",
            "--lifespan", "off", "--no-access-log", "--timeout-keep-alive", "10",
        ])
    image_ids = {}
    for tag in dict.fromkeys(image for image, _, _ in engines.values()):
        image = inspect("image", tag)
        if (image["Os"], image["Architecture"], image["Config"]["User"]) != ("linux", "amd64", "65532:65532"):
            parser.error(f"{tag} must be Linux amd64 and use UID/GID 65532")
        image_ids[tag] = image["Id"]
    inputs = {options.image: seals(options.image)}
    if options.baseline_image:
        earlier = seals(options.baseline_image)
        inputs[options.baseline_image] = earlier
        for name in ("benchmarks/web/typed_reference.py", "benchmarks/web/http_load.rs",
                     "web-runtime/examples/rust_http_reference.rs", "Cargo.lock"):
            if earlier[name] != inputs[options.image][name]:
                parser.error(f"benchmark input changed between images: {name}")
    options.output.mkdir(parents=True, exist_ok=False)
    output = options.output / "results.json"
    engine = json.loads(docker("info", "--format", "{{json .}}").stdout)
    result = {
        "schema_version": 1, "started_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": platform.platform(), "docker": {k: engine.get(k) for k in ("ServerVersion", "KernelVersion", "NCPU")},
        "images": image_ids, "build_input_hashes": inputs,
        "asgi_source_sha256": HOST["sha256"](ASGI_APP) if options.cpython_image else None,
        "connection": options.connection, "workloads": options.workload,
        "seconds_per_trial": options.seconds, "repeats": options.repeats,
        "concurrency": options.concurrency, "server_cpus": 1, "client_cpus": 2,
        "runs": {}, "passed": False,
    }
    token = f"pyrustc-typed-{uuid4().hex[:8]}"
    network = f"{token}-net"
    docker("network", "create", "--internal", network)
    try:
        for engine, invocation in engines.items():
            result["runs"][engine] = measure(options, network, token, engine, *invocation)
        result["passed"] = True
    finally:
        result["summary"] = summarize(result["runs"])
        result["finished_at_utc"] = datetime.now(timezone.utc).isoformat()
        output.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        docker("network", "rm", network, check=False)


if __name__ == "__main__":
    main()
