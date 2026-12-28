"""Compare the reference web apps over a local Linux Docker network."""

from __future__ import annotations

import argparse
import csv
from datetime import datetime, timezone
import hashlib
import io
import json
from math import isfinite
from pathlib import Path
import platform
import statistics
import subprocess
import time
import uuid

ROOT = Path(__file__).resolve().parent.parent
EVIDENCE = ROOT / "docs/evidence/native-web.json"
DEFAULT_DATABASE = ROOT / "target/compat-linux-projected-django-original-http-v105/verification/reference.sqlite3"
TEMPLATES = ROOT / "compat/web/apps/django_reference/templates"
NATIVE_IMAGES = {
    "fastapi": "pyrustc-original-fastapi-projected-original-http-v131:local",
    "django": "pyrustc-original-django-projected-original-http-v105:local",
}
WORKLOADS = {
    "fastapi": ("health", "validated-post", "invalid-post"),
    "django": ("health", "orm", "template"),
}
STACK_BYTES = 64 * 1024 * 1024
PORT = 8000
SHUTDOWN_DRAIN_SECONDS = 2


def docker(*args, timeout=30, check=True):
    result = subprocess.run(["docker", *map(str, args)], capture_output=True, text=True,
                            encoding="utf-8", errors="replace", timeout=timeout)
    if check and result.returncode:
        raise RuntimeError(f"docker {args[0]} failed: {result.stderr.strip()}")
    return result


def inspect(kind, name):
    return json.loads(docker(kind, "inspect", name, "--format", "{{json .}}").stdout)


def bind(source, destination):
    value = io.StringIO(newline="")
    csv.writer(value, lineterminator="").writerow(
        ["type=bind", f"source={source.resolve(strict=True)}", f"target={destination}", "readonly"]
    )
    return ["--mount", value.getvalue()]


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def process_memory(container):
    status = docker("exec", container, "/bin/cat", "/proc/1/status").stdout
    fields = {}
    for line in status.splitlines():
        key, _, value = line.partition(":")
        if key in ("VmRSS", "VmHWM", "Threads"):
            fields[key] = int(value.split()[0])
    return {"rss_kib": fields["VmRSS"], "peak_rss_kib": fields["VmHWM"], "threads": fields["Threads"]}


def load(image, network, client, server_ip, framework, workload, concurrency, *extra, timeout):
    # A fresh namespace per trial keeps TCP TIME_WAIT state from accumulating across trials.
    try:
        result = docker(
            "run", "--rm", "--network", network, "--name", client, "--read-only",
            "--sysctl", "net.ipv4.ip_local_port_range=1024 65535",
            *bind(ROOT / "scripts/benchmark-web-load.py", "/bench/benchmark-web-load.py"),
            *bind(EVIDENCE, "/bench/native-web.json"), "--entrypoint", "python", image,
            "-I", "-B", "/bench/benchmark-web-load.py", "--host", server_ip,
            "--port", PORT, "--framework", framework, "--workload", workload,
            "--concurrency", concurrency, "--evidence", "/bench/native-web.json",
            *extra, timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        docker("rm", "-f", client, check=False)
        raise
    return json.loads(result.stdout)


def run_app(options, framework, implementation, image, network, client, token):
    container = f"{token}-{framework}-{implementation}"
    resources = ["--network", network, "--name", container, "--read-only", "--cpus", options.cpus,
                 "--ulimit", f"stack={STACK_BYTES}:{STACK_BYTES}"]
    app_args = [PORT, "0.0.0.0"]
    if implementation in ("cpython", "rust"):
        app_args.insert(0, framework)
    if framework == "django":
        resources.extend(bind(options.database, "/app/reference.sqlite3"))
        resources.extend(["--env", "PYRUSTC_DJANGO_DATABASE=file:/app/reference.sqlite3?mode=ro",
                          "--env", "DJANGO_SETTINGS_MODULE=reference_project.settings"])
        if implementation in ("native", "native-before"):
            resources.extend(bind(TEMPLATES, "/src/compat/web/apps/django_reference/templates"))
    print(f"{framework}/{implementation} launching", flush=True)
    started = time.monotonic()
    try:
        docker("run", "-d", *resources, image, *app_args)
        server_ip = inspect("container", container)["NetworkSettings"]["Networks"][network]["IPAddress"]
        target = (options.cpython_image, network, client, server_ip, framework)
        load(*target, "health", 1, "--preflight-only",
             "--startup-timeout", options.startup_timeout, timeout=options.startup_timeout + 20)
        result = {"framework": framework, "implementation": implementation, "image": image,
                  "health_ready_wall_seconds": time.monotonic() - started,
                  "ready_process_memory": process_memory(container), "trials": []}
        for repeat in range(options.repeats):
            # Rotate concurrency order while keeping workload order aligned.
            levels = options.concurrency if repeat % 2 == 0 else reversed(options.concurrency)
            for concurrency in levels:
                for workload in WORKLOADS[framework]:
                    trial = load(*target, workload, concurrency,
                                 "--seconds", options.seconds, "--warmup", options.warmup, "--timeout", 30,
                                 timeout=options.seconds + 135)
                    result["trials"].append({"repeat": repeat + 1, "result": trial})
                    print(f"{framework}/{implementation} {workload} c{concurrency} "
                          f"repeat {repeat + 1}/{options.repeats}", flush=True)
        result["loaded_process_memory"] = process_memory(container)
        # Give the bridge time to finish bookkeeping after the last response.
        time.sleep(SHUTDOWN_DRAIN_SECONDS)
        docker("stop", "--time", 10, container, timeout=20)
        state = inspect("container", container)["State"]
        result["server_exit_code"] = state["ExitCode"]
        result["shutdown_drain_seconds"] = SHUTDOWN_DRAIN_SECONDS
        result["server_stop_ok"] = state["ExitCode"] in (0, 143) and not state["OOMKilled"]
        if not result["server_stop_ok"]:
            # Shutdown is separate from the timed requests, which all completed and matched.
            logs = docker("logs", "--tail", 30, container, check=False)
            result["server_stop_log_tail"] = logs.stdout + logs.stderr
            print(f"{framework}/{implementation} exited with {state['ExitCode']} after measurement", flush=True)
        if state["OOMKilled"]:
            result["server_oom_killed"] = True
        return result
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ValueError) as error:
        logs = docker("logs", "--tail", 20, container, check=False)
        if logs.stdout or logs.stderr:
            raise RuntimeError(f"{error}\nServer log tail:\n{logs.stdout}{logs.stderr}") from error
        raise
    finally:
        docker("rm", "-f", container, check=False)


def summarize(runs):
    rows = []
    for run in runs:
        groups = {}
        for trial in run["trials"]:
            value = trial["result"]
            groups.setdefault((value["workload"], value["concurrency"]), []).append(value)
        for (workload, concurrency), group in sorted(groups.items()):
            row = {
                "framework": run["framework"], "implementation": run["implementation"],
                "workload": workload, "concurrency": concurrency, "repeats": len(group),
                "verified_requests": sum(value["requests"] for value in group),
                "smallest_trial_requests": min(value["requests"] for value in group),
                "median_requests_per_second": statistics.median(value["requests_per_second"] for value in group),
            }
            for percentile in ("p50", "p95", "p99"):
                row[f"median_{percentile}_ms"] = statistics.median(
                    value["latency_ms"][percentile] for value in group
                )
            rows.append(row)
    return rows


def save(result, output):
    (output / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    rows = summarize(result["runs"])
    if rows:
        with (output / "summary.csv").open("w", encoding="utf-8", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpython-image", default="pyrustc-web-benchmark-cpython:local")
    parser.add_argument("--fastapi-image", default=NATIVE_IMAGES["fastapi"])
    parser.add_argument("--django-image", default=NATIVE_IMAGES["django"])
    parser.add_argument("--before-fastapi-image", help="optional prior native FastAPI image")
    parser.add_argument("--before-django-image", help="optional prior native Django image")
    parser.add_argument("--rust-image", help="optional handwritten Hyper control for the timed routes")
    parser.add_argument("--database", type=Path, default=DEFAULT_DATABASE)
    parser.add_argument("--framework", choices=("all", *WORKLOADS), default="all")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seconds", type=float, default=5)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--concurrency", type=int, nargs="+", default=[1, 4])
    parser.add_argument("--cpus", type=float, default=1)
    parser.add_argument("--startup-timeout", type=int, default=240)
    options = parser.parse_args()
    if (not isfinite(options.seconds) or not isfinite(options.cpus)
            or min(options.seconds, options.repeats, options.cpus, options.startup_timeout, *options.concurrency) <= 0
            or options.warmup < 0 or len(set(options.concurrency)) != len(options.concurrency)):
        parser.error("positive distinct concurrency levels and positive budgets are required")
    frameworks = list(WORKLOADS) if options.framework == "all" else [options.framework]
    database_digest = sha256(options.database) if "django" in frameworks else None
    evidence = json.loads(EVIDENCE.read_bytes())
    if database_digest is not None:
        django_evidence = next(run for run in evidence["runs"] if run["framework"] == "django")
        if database_digest != django_evidence["sqlite_fixture_sha256_before_and_after"]:
            parser.error("SQLite fixture differs from the sealed reference")
    selected = {}
    for framework in frameworks:
        engines = [("cpython", options.cpython_image), ("native", getattr(options, f"{framework}_image"))]
        if framework == "django":
            engines.reverse()
        if before := getattr(options, f"before_{framework}_image"):
            engines.insert(0, ("native-before", before))
        if options.rust_image:
            engines.append(("rust", options.rust_image))
        selected[framework] = engines
    images = {}
    for tag in dict.fromkeys(tag for engines in selected.values() for _, tag in engines):
        data = inspect("image", tag)
        if (data["Os"], data["Architecture"]) != ("linux", "amd64") or data["Config"]["User"] != "65532:65532":
            parser.error(f"image {tag} must be Linux amd64 and run as UID/GID 65532")
        images[tag] = data["Id"]
    output = options.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    token = "pyrustc-bench-" + uuid.uuid4().hex[:10]
    network, client = f"{token}-net", f"{token}-client"
    engine = json.loads(docker("info", "--format", "{{json .}}").stdout)
    result = {
        "schema_version": 1, "started_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": platform.platform(),
        "docker": {k: engine.get(k) for k in ("ServerVersion", "NCPU", "MemTotal", "KernelVersion", "CgroupVersion")},
        "protocol": {"seconds_per_trial": options.seconds, "repeats": options.repeats,
                     "warmup_requests_per_trial": options.warmup, "server_cpu_quota": options.cpus,
                     "concurrency": options.concurrency, "server_stack_bytes": STACK_BYTES,
                     "timing": "HTTP/1.1 fresh TCP per request to the server IP, including response body read",
                     "client": "separate Linux container and fresh TCP namespace per trial",
                     "memory": "server PID 1 Linux VmRSS and VmHWM from /proc/1/status"},
        "images": images, "reference_evidence_sha256": sha256(EVIDENCE),
        "sqlite_sha256_before": database_digest, "runs": [], "passed": False,
    }
    if options.rust_image:
        result["rust_reference_scope"] = "Handwritten Hyper control for the timed route operations and verified responses"
    try:
        docker("network", "create", "--internal", network)
        for framework, engines in selected.items():
            for implementation, tag in engines:
                result["runs"].append(run_app(options, framework, implementation, tag, network, client, token))
                save(result, output)
        result["sqlite_sha256_after"] = sha256(options.database) if database_digest else None
        if result["sqlite_sha256_after"] != database_digest:
            raise RuntimeError("SQLite fixture changed during the benchmark")
        result["all_servers_stop_ok"] = all(run["server_stop_ok"] for run in result["runs"])
        result["passed"] = not any(run.get("server_oom_killed", False) for run in result["runs"])
        if not result["passed"]:
            raise RuntimeError("a server was killed by the container memory limit")
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ValueError) as error:
        result["error"] = str(error)
        raise
    finally:
        result["finished_at_utc"] = datetime.now(timezone.utc).isoformat()
        docker("rm", "-f", client, check=False)
        docker("network", "rm", network, check=False)
        save(result, output)


if __name__ == "__main__":
    main()
