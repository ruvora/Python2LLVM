"""Measure sustained offered rates for the original web apps in local Linux Docker."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
from math import ceil, isqrt
from pathlib import Path
import platform
import runpy
import subprocess
import time
from uuid import uuid4


HOST = runpy.run_path(str(Path(__file__).with_name("benchmark-web.py")))
docker, inspect, bind, sha256, preflight = (HOST[k] for k in ("docker", "inspect", "bind", "sha256", "load"))
ROOT, EVIDENCE, TEMPLATES, WORKLOADS, PORT, STACK_BYTES = (
    HOST[k] for k in ("ROOT", "EVIDENCE", "TEMPLATES", "WORKLOADS", "PORT", "STACK_BYTES")
)
CLIENT_SCRIPT = Path(__file__).with_name("benchmark-web-capacity-load.py")
IMAGES = {
    "fastapi": "pyrustc-original-fastapi-projected-original-http-guarded-v144:local",
    "django": "pyrustc-original-django-projected-guarded-v144:local",
    "rust": "pyrustc-original-web-rust:local",
    "cpython": "pyrustc-web-benchmark-cpython:local",
}
DATABASE = ROOT / "target/compat-linux-projected-django-guarded-v144/verification/reference.sqlite3"
IMPLEMENTATIONS = ("native", "cpython", "rust")
CLIENT_TIMEOUT = 2


def save(result, path):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    # Windows readers can hold the current file open briefly while displaying progress.
    for attempt in range(3):
        try:
            temporary.replace(path)
            return
        except PermissionError:
            if attempt == 2:
                raise
            time.sleep(0.1)


def ready_memory(server):
    result = HOST["process_memory"](server)
    output = docker("exec", server, "/bin/cat", "/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory.peak").stdout
    result["memory_current_bytes"], result["memory_peak_bytes"] = (int(line) for line in output.splitlines())
    return result


def measure(rate, repeat, options, framework, network, name, server, address):
    seconds = max(options.seconds, ceil(options.minimum_requests / rate))
    try:
        process = docker(
            "run", "--rm", "--network", network, "--name", name, "--read-only", "--cpus", 2,
            "--pid", f"container:{server}", "--cgroupns", "host",
            "--sysctl", "net.ipv4.ip_local_port_range=1024 65535",
            *bind(CLIENT_SCRIPT, "/bench/benchmark-web-capacity-load.py"),
            *bind(ROOT / "scripts/benchmark-web-load.py", "/bench/benchmark-web-load.py"),
            *bind(EVIDENCE, "/bench/native-web.json"), "--entrypoint", "python", options.cpython_image,
            "-I", "-B", "/bench/benchmark-web-capacity-load.py", "--host", address, "--port", PORT,
            "--framework", framework, "--evidence", "/bench/native-web.json", "--rate", rate,
            "--seconds", seconds, "--workers", options.workers, "--timeout", CLIENT_TIMEOUT,
            "--warmup", 3, "--measure-server", timeout=seconds + 60,
        )
    except subprocess.TimeoutExpired:
        docker("rm", "-f", name, check=False)
        raise
    load = json.loads(process.stdout)
    dispositions = ("completed_requests", "failed_requests", "dropped_requests", "expired_requests")
    if (load["offered_requests"] != rate * seconds or load["offered_requests_per_second"] != rate
            or load["case_order"] != list(WORKLOADS[framework]) or load["requested_seconds"] != seconds
            or sum(load[k] for k in dispositions) != load["offered_requests"]
            or any(sum(case[k] for case in load["cases"].values()) != load[k] for k in dispositions)):
        raise RuntimeError(f"{framework} load generator did not offer the full scheduled stream")
    server_data = load.pop("server")
    if server_data["cpu_quota_usec"] != server_data["cpu_period_usec"]:
        raise RuntimeError(f"{framework} server had a different CPU quota")
    return {"rate": rate, "repeat": repeat, "seconds": seconds, "load": load, "server": server_data}


def trial_passes(trial, limit):
    load = trial["load"]
    return (load["completed_requests"] == load["offered_requests"] and load["latency_ms"] is not None
            and load["latency_ms"]["p95"] <= limit
            and not any(load[field] for field in ("failed_requests", "dropped_requests", "expired_requests")))


def candidate(samples, limit, ceiling):
    """Refine between the best demonstrated rate and the next failed rate."""
    lower = max((rate for rate, trials in samples.items() if all(trial_passes(t, limit) for t in trials)), default=0)
    if lower == ceiling or not lower:
        return None
    upper = min(rate for rate in samples if rate > lower)
    if upper - lower <= max(1, lower // 20):
        return None
    return max(lower + 1, isqrt(lower * upper))


def run_server(options, framework, implementation, image, image_id, token, network, result, path):
    name, client = f"{token}-{framework}-{implementation}", f"{token}-client"
    resources = ["--network", network, "--name", name, "--read-only", "--cpus", 1,
                 "--ulimit", f"stack={STACK_BYTES}:{STACK_BYTES}"]
    if framework == "django":
        resources.extend(bind(options.database, "/app/reference.sqlite3"))
        resources.extend(["--env", "PYRUSTC_DJANGO_DATABASE=file:/app/reference.sqlite3?mode=ro",
                          "--env", "DJANGO_SETTINGS_MODULE=reference_project.settings"])
        if implementation == "native":
            resources.extend(bind(TEMPLATES, "/src/compat/web/apps/django_reference/templates"))
    arguments = [PORT, "0.0.0.0"]
    if implementation != "native":
        arguments.insert(0, framework)
    started = time.monotonic()
    print(f"{framework}/{implementation} launching", flush=True)
    try:
        docker("run", "-d", *resources, image_id, *arguments)
        address = inspect("container", name)["NetworkSettings"]["Networks"][network]["IPAddress"]
        preflight(options.cpython_image, network, client, address, framework, "health", 1,
                  "--preflight-only", "--startup-timeout", 240, timeout=260)
        run = {"framework": framework, "implementation": implementation, "image": image, "image_id": image_id,
               "ready_wall_seconds": time.monotonic() - started, "ready": ready_memory(name), "trials": []}
        result["runs"].append(run)
        samples = {}

        def measure_rate(rate):
            trials = []
            for repeat in range(1, options.repeats + 1):
                trial = measure(rate, repeat, options, framework, network, client, name, address)
                run["trials"].append(trial)
                trials.append(trial)
                load = trial["load"]
                p95 = load["latency_ms"]["p95"] if load["latency_ms"] else None
                print(f"{framework}/{implementation} {rate} req/s trial {repeat}/{options.repeats} "
                      f"verified={load['completed_requests']}/{load['offered_requests']} p95={p95} ms", flush=True)
                save(result, path)
            samples[rate] = trials

        for rate in options.common_rates:
            measure_rate(rate)
        for limit in options.p95_limits_ms:
            for _ in range(options.refinements):
                rate = candidate(samples, limit, options.common_rates[-1])
                if rate is None:
                    break
                measure_rate(rate)

        time.sleep(HOST["SHUTDOWN_DRAIN_SECONDS"])
        docker("stop", "--time", 10, name, timeout=20)
        state = inspect("container", name)["State"]
        run["server_exit_code"] = state["ExitCode"]
        run["oom_killed"] = state["OOMKilled"]
        run["server_stop_ok"] = state["ExitCode"] in (0, 143) and not state["OOMKilled"]
        if not run["server_stop_ok"]:
            logs = docker("logs", "--tail", 30, name, check=False)
            run["server_stop_log_tail"] = logs.stdout + logs.stderr
            print(f"{framework}/{implementation} exited with {state['ExitCode']}", flush=True)
        save(result, path)
    except Exception:
        logs = docker("logs", "--tail", 12, name, check=False)
        if logs.returncode == 0 and (logs.stdout or logs.stderr):
            print(logs.stdout + logs.stderr, flush=True)
        raise
    finally:
        docker("rm", "-f", name, check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--framework", choices=("all", *WORKLOADS), default="all")
    parser.add_argument("--implementation", choices=("all", *IMPLEMENTATIONS), default="all")
    parser.add_argument("--common-rates", nargs="+", type=int, default=[1, 10, 100, 300])
    parser.add_argument("--p95-limits-ms", nargs="+", type=int, default=[100, 500])
    parser.add_argument("--seconds", type=int, default=12)
    parser.add_argument("--minimum-requests", type=int, default=24)
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--refinements", type=int, default=5)
    parser.add_argument("--workers", type=int, default=16)
    parser.add_argument("--traffic-rps", type=int, default=600)
    parser.add_argument("--min-replicas", type=int, default=2)
    for role, image in IMAGES.items():
        parser.add_argument(f"--{role}-image", default=image)
    parser.add_argument("--database", type=Path, default=DATABASE)
    options = parser.parse_args()
    if (min(options.seconds, options.minimum_requests, options.repeats, options.workers, options.traffic_rps,
            options.min_replicas, *options.common_rates, *options.p95_limits_ms) < 1 or options.refinements < 0
            or sorted(set(options.common_rates)) != options.common_rates
            or sorted(set(options.p95_limits_ms)) != options.p95_limits_ms
            or max(options.common_rates) * options.seconds > 50_000 or options.minimum_requests > 50_000):
        parser.error("use positive trial budgets, ascending distinct rates and limits, and at most 50,000 requests per trial")
    frameworks = list(WORKLOADS) if options.framework == "all" else [options.framework]
    implementations = IMPLEMENTATIONS if options.implementation == "all" else (options.implementation,)
    selected = {(framework, engine): getattr(options, f"{framework if engine == 'native' else engine}_image")
                for framework in frameworks for engine in implementations}
    image_ids = {}
    for tag in dict.fromkeys([options.cpython_image, *selected.values()]):
        image = inspect("image", tag)
        if (image["Os"], image["Architecture"], image["Config"]["User"]) != ("linux", "amd64", "65532:65532"):
            parser.error(f"{tag} must be Linux amd64 and use UID/GID 65532")
        image_ids[tag] = image["Id"]
    database_hash = None
    if "django" in frameworks:
        database_hash = sha256(options.database)
        evidence = json.loads(EVIDENCE.read_bytes())
        django = next(run for run in evidence["runs"] if run["framework"] == "django")
        if database_hash != django["sqlite_fixture_sha256_before_and_after"]:
            parser.error("SQLite fixture differs from the sealed reference")
    options.output.mkdir(parents=True, exist_ok=False)
    path = options.output / "results.json"
    engine = json.loads(docker("info", "--format", "{{json .}}").stdout)
    token = f"pyrustc-cap-{uuid4().hex[:8]}"
    network = f"{token}-net"
    result = {
        "schema_version": 1, "started_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": platform.platform(),
        "docker": {k: engine.get(k) for k in ("ServerVersion", "NCPU", "MemTotal", "KernelVersion", "CgroupVersion")},
        "frameworks": frameworks, "images": image_ids,
        "protocol": {"common_rates": options.common_rates, "p95_limits_ms": options.p95_limits_ms,
                     "traffic_rps": options.traffic_rps, "min_replicas": options.min_replicas,
                     "repeats": options.repeats, "seconds_per_trial": options.seconds,
                     "minimum_requests_per_trial": options.minimum_requests, "refinements_per_limit": options.refinements,
                     "server_cpus": 1, "client_cpus": 2, "client_workers": options.workers,
                     "socket_timeout_seconds": CLIENT_TIMEOUT, "warmup_requests": 3,
                     "workload_cycle": {f: WORKLOADS[f] for f in frameworks},
                     "connection": "HTTP/1.1 fresh TCP per request",
                     "latency": "scheduled arrival to verified full response, including client queue time",
                     "cpu": "target cgroup v2 usage_usec delta, measured from the client cgroup after warmup",
                     "memory": "target process VmRSS/VmHWM and target cgroup memory.current/peak"},
        "client_script_sha256": sha256(CLIENT_SCRIPT), "reference_evidence_sha256": sha256(EVIDENCE),
        "sqlite_sha256_before": database_hash, "runs": [], "passed": False,
    }
    options.cpython_image = image_ids[options.cpython_image]
    try:
        docker("network", "create", "--internal", network)
        for (framework, implementation), image in selected.items():
            run_server(options, framework, implementation, image, image_ids[image], token, network, result, path)
        result["sqlite_sha256_after"] = sha256(options.database) if database_hash is not None else None
        if result["sqlite_sha256_after"] != database_hash:
            raise RuntimeError("SQLite fixture changed during the benchmark")
        result["all_servers_stop_ok"] = all(run["server_stop_ok"] for run in result["runs"])
        result["passed"] = result["all_servers_stop_ok"]
        if not result["passed"]:
            raise RuntimeError("a server failed to stop cleanly")
    finally:
        result["finished_at_utc"] = datetime.now(timezone.utc).isoformat()
        save(result, path)
        docker("rm", "-f", f"{token}-client", check=False)
        docker("network", "rm", network, check=False)


if __name__ == "__main__":
    main()
