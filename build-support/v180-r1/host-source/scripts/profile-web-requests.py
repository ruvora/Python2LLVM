"""Profile the sealed original HTTP requests in existing Linux server images."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import csv
import io
import json
from pathlib import Path
import runpy
import subprocess
import time
from uuid import uuid4


CAPACITY = runpy.run_path(str(Path(__file__).with_name("benchmark-web-capacity.py")))
HOST = CAPACITY["HOST"]
docker, inspect, bind, sha256, preflight = (HOST[k] for k in ("docker", "inspect", "bind", "sha256", "load"))
ROOT, EVIDENCE, TEMPLATES, WORKLOADS, PORT, STACK_BYTES = (
    HOST[k] for k in ("ROOT", "EVIDENCE", "TEMPLATES", "WORKLOADS", "PORT", "STACK_BYTES")
)
PROFILE_IMAGE = "pyrustc-web-profiler:local"
DEFAULT_SAMPLING = {"fastapi": (149, 32), "django": (59, 24)}
CPROFILE_PREFIX = "PYRUSTC_CPROFILE "


def output_mount(path):
    value = io.StringIO(newline="")
    csv.writer(value, lineterminator="").writerow(["type=bind", f"source={path.resolve(strict=True)}", "target=/out"])
    return ["--mount", value.getvalue()]


def load_trial(options, network, server, address, name, framework, case):
    try:
        result = docker(
            "run", "--rm", "--network", network, "--name", name, "--read-only", "--cpus", 2,
            "--pid", f"container:{server}", "--cgroupns", "host",
            *bind(CAPACITY["CLIENT_SCRIPT"], "/bench/benchmark-web-capacity-load.py"),
            *bind(ROOT / "scripts/benchmark-web-load.py", "/bench/benchmark-web-load.py"),
            *bind(EVIDENCE, "/bench/native-web.json"), "--entrypoint", "python", options.cpython_image,
            "-I", "-B", "/bench/benchmark-web-capacity-load.py", "--host", address, "--port", PORT,
            "--framework", framework, "--evidence", "/bench/native-web.json", "--workloads", case,
            "--rate", getattr(options, f"{framework}_rate"), "--seconds", options.seconds,
            "--workers", 4, "--timeout", 3, "--warmup", 3, "--measure-server", timeout=options.seconds + 60,
        )
    except subprocess.TimeoutExpired:
        docker("rm", "-f", name, check=False)
        raise
    trial = json.loads(result.stdout)
    if (trial["completed_requests"] != trial["offered_requests"] or trial["case_order"] != [case]
            or trial["server"]["cpu_quota_usec"] != trial["server"]["cpu_period_usec"]):
        raise RuntimeError(f"{framework}/{case} profile load did not complete at the expected configuration: "
                           f"{trial['error_samples']}")
    return trial


def collector_options(server, output):
    return ["--network", "none", "--pid", f"container:{server}", "--cap-add", "PERFMON", "--cap-add", "SYS_PTRACE",
            "--security-opt", "seccomp=unconfined", *output_mount(output)]


def stop_collector(name):
    if inspect("container", name)["State"]["Running"]:
        docker("kill", "--signal", "INT", name)
    docker("wait", name, timeout=30)


def print_trial(label, trial):
    cpu_ms = trial["server"]["cpu_usage_usec"] / 1000 / trial["completed_requests"]
    print(f"{label}: {trial['completed_requests']} checked, {cpu_ms:.3f} CPU ms/request, "
          f"p95 {trial['latency_ms']['p95']:.2f} ms", flush=True)


def profile_server(options, framework, engine, network, token):
    name = f"{token}-{framework}-{engine}"
    client, collector, decoder = f"{token}-client", f"{token}-perf", f"{token}-decode"
    prefix = f"{framework}-{engine}"
    sample_hz, max_stack = options.sampling[framework]
    image = getattr(options, f"{framework if engine == 'native' else 'cpython'}_image")
    cases = [case for case in WORKLOADS[framework] if options.workload in (None, case)]
    mounts = ["--network", network, "--name", name, "--read-only", "--cpus", 1,
              "--ulimit", f"stack={STACK_BYTES}:{STACK_BYTES}"]
    if framework == "django":
        mounts.extend(bind(options.database, "/app/reference.sqlite3"))
        mounts.extend(["--env", "PYRUSTC_DJANGO_DATABASE=file:/app/reference.sqlite3?mode=ro",
                       "--env", "DJANGO_SETTINGS_MODULE=reference_project.settings"])
        if engine == "native":
            mounts.extend(bind(TEMPLATES, "/src/compat/web/apps/django_reference/templates"))
    if engine == "native":
        mounts.extend(["--env", "PYRUSTC_TRACE_WEB_GC=1"])
        if options.heap_activity:
            mounts.extend(["--env", "PYRUSTC_TRACE_WEB_ACTIVITY=1"])
        command = [image, PORT, "0.0.0.0"]
    else:
        mounts.extend(bind(ROOT / "scripts/profile-web-cpython.py", "/bench/profile-web-cpython.py"))
        mounts.extend(["--entrypoint", "python"])
        command = [image, "-I", "-B", "/bench/profile-web-cpython.py", framework, PORT, "0.0.0.0"]
    print(f"{framework}/{engine} launching", flush=True)
    result = {"framework": framework, "engine": engine, "image": image, "workloads": {}}
    try:
        docker("run", "-d", *mounts, *command)
        state = inspect("container", name)
        address = state["NetworkSettings"]["Networks"][network]["IPAddress"]
        result["image_id"] = state["Image"]
        preflight(options.cpython_image, network, client, address, framework, "health", 1,
                  "--preflight-only", "--startup-timeout", 240, timeout=260)
        for case in cases:
            trial = load_trial(options, network, name, address, client, framework, case)
            result["workloads"][case] = {"baseline": trial}
            print_trial(f"{framework}/{engine}/{case} baseline", trial)

        if options.sqlite_syscalls:
            trace_file = f"{prefix}.sqlite-syscalls.txt"
            settings = collector_options(name, options.output)
            docker("run", "-d", "--name", collector, *settings, options.profiler_image, "strace",
                   "-f", "-p", 1, "-ttt", "-T", "-y", "-s", 0, "-P", "/app/reference.sqlite3",
                   "-e", "trace=openat,close,pread64,fcntl,newfstatat,statx,lseek", "-o", f"/out/{trace_file}")
            time.sleep(0.5)
            if not inspect("container", collector)["State"]["Running"]:
                raise RuntimeError(docker("logs", collector, check=False).stderr)
            trial = load_trial(options, network, name, address, client, framework, "orm")
            stop_collector(collector)
            result["workloads"]["orm"]["profiled"] = trial
            result["sqlite_syscalls_file"] = trace_file
            print_trial(f"{framework}/{engine}/orm syscall trace", trial)
        elif engine == "native":
            raw_path = f"/out/{prefix}.perf.data"
            settings = collector_options(name, options.output)
            expose_binary = 'mkdir -p /app\nln -s /proc/1/root/app/app /app/app\n'
            docker("run", "-d", "--name", collector, *settings, options.profiler_image, "/bin/sh", "-ceu",
                   expose_binary + 'exec perf record "$@"', "profile-samples",
                   "-e", "cpu-clock", "-F", sample_hz, "--clockid", "mono", "-g", "--call-graph", "dwarf,8192",
                   "-p", 1, "-o", raw_path)
            time.sleep(0.5)
            if not inspect("container", collector)["State"]["Running"]:
                raise RuntimeError(docker("logs", collector, check=False).stderr)
            for case in cases:
                trial = load_trial(options, network, name, address, client, framework, case)
                result["workloads"][case]["profiled"] = trial
                print_trial(f"{framework}/{engine}/{case} sampled", trial)
            stop_collector(collector)
            report = docker("logs", collector)
            (options.output / f"{prefix}.perf.log").write_text(report.stdout + report.stderr, encoding="utf-8")
            result["native_stacks_file"] = f"{prefix}.stacks.txt"
            # Preserve the measurement windows even if decoding the ELF is interrupted.
            (options.output / f"{prefix}.windows.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
            docker("run", "--rm", "--name", decoder, *settings, options.profiler_image, "/bin/sh", "-ceu",
                   expose_binary + 'readelf -SW /app/app > "$2"\n'
                   'perf script -i "$1" --ns --max-stack "$4" > "$3"', "profile-symbols",
                   raw_path, f"/out/{prefix}.elf-sections.txt", f"/out/{prefix}.stacks.txt", max_stack, timeout=300)
        else:
            for case in cases:
                docker("kill", "--signal", "USR1", name)
                trial = load_trial(options, network, name, address, client, framework, case)
                docker("kill", "--signal", "USR2", name)
                result["workloads"][case]["profiled"] = trial
                print_trial(f"{framework}/{engine}/{case} instrumented", trial)
            logs = docker("logs", name).stdout
            profiles = [json.loads(line.removeprefix(CPROFILE_PREFIX)) for line in logs.splitlines()
                        if line.startswith(CPROFILE_PREFIX)]
            if len(profiles) != len(cases):
                raise RuntimeError(f"{framework}: missing cProfile segments")
            for case, profile in zip(cases, profiles, strict=True):
                result["workloads"][case]["cpython_profile"] = profile

        time.sleep(2)
        docker("stop", "--time", 10, name, timeout=20)
        result["exit_code"] = inspect("container", name)["State"]["ExitCode"]
        logs = docker("logs", "--timestamps", name)
        (options.output / f"{prefix}.server.log").write_text(logs.stdout + logs.stderr, encoding="utf-8")
        if result["exit_code"] != 0:
            raise RuntimeError(f"{framework}/{engine} exited with {result['exit_code']}")
        return result
    except Exception:
        for container in (name, collector):
            logs = docker("logs", "--tail", 8, container, check=False)
            if logs.returncode == 0:
                print((logs.stdout + logs.stderr)[:5000], flush=True)
        raise
    finally:
        for container in (client, collector, decoder, name):
            docker("rm", "-f", container, check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--framework", choices=("all", *WORKLOADS), default="all")
    parser.add_argument("--implementation", choices=("all", "native", "cpython"), default="all")
    parser.add_argument("--workload", help="single sealed workload for a targeted profile")
    parser.add_argument("--sqlite-syscalls", action="store_true", help="trace only file syscalls in Django ORM windows")
    parser.add_argument("--heap-activity", action="store_true", help="log cumulative native compatibility-heap activity")
    parser.add_argument("--seconds", type=int, default=12)
    parser.add_argument("--fastapi-rate", type=int, default=8)
    parser.add_argument("--django-rate", type=int, default=2)
    parser.add_argument("--sample-hz", type=int, help="override the sample frequency for each selected framework")
    parser.add_argument("--max-stack", type=int, help="override the decoded stack depth for each selected framework")
    parser.add_argument("--database", type=Path, default=CAPACITY["DATABASE"])
    parser.add_argument("--profiler-image", default=PROFILE_IMAGE)
    for engine in ("fastapi", "django", "cpython"):
        parser.add_argument(f"--{engine}-image", default=CAPACITY["IMAGES"][engine])
    options = parser.parse_args()
    if options.sqlite_syscalls:
        if options.framework not in ("all", "django") or options.workload not in (None, "orm"):
            parser.error("SQLite syscall tracing supports the Django ORM workload")
        options.framework, options.workload = "django", "orm"
    frameworks = list(WORKLOADS) if options.framework == "all" else [options.framework]
    options.sampling = {f: (DEFAULT_SAMPLING[f][0] if options.sample_hz is None else options.sample_hz,
                            DEFAULT_SAMPLING[f][1] if options.max_stack is None else options.max_stack) for f in frameworks}
    if min(options.seconds, options.fastapi_rate, options.django_rate, *(v for p in options.sampling.values() for v in p)) < 1 or (
            options.workload and any(options.workload not in WORKLOADS[f] for f in frameworks)):
        parser.error("positive budgets and a workload common to the selected frameworks are required")
    db_hash = sha256(options.database) if "django" in frameworks else None
    if db_hash:
        evidence = json.loads(EVIDENCE.read_bytes())
        django = next(run for run in evidence["runs"] if run["framework"] == "django")
        if db_hash != django["sqlite_fixture_sha256_before_and_after"]:
            parser.error("SQLite fixture differs from the sealed reference")
    options.output.mkdir(parents=True, exist_ok=False)
    result = {"started_at_utc": datetime.now(timezone.utc).isoformat(), "database_sha256": db_hash,
              "evidence_sha256": sha256(EVIDENCE), "client_sha256": sha256(CAPACITY["CLIENT_SCRIPT"]),
              "server_cpu_quota": 1, "heap_activity_logging": options.heap_activity,
              "sampling": {f: {"frequency_hz": hz, "max_stack": depth} for f, (hz, depth) in options.sampling.items()},
              "seconds_per_trace": options.seconds, "runs": []}
    implementations = ("native", "cpython") if options.implementation == "all" else (options.implementation,)
    token = f"pyrustc-profile-{uuid4().hex[:8]}"
    network = f"{token}-net"
    try:
        docker("network", "create", "--internal", network)
        for framework in frameworks:
            for engine in implementations:
                result["runs"].append(profile_server(options, framework, engine, network, token))
                (options.output / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        if db_hash and sha256(options.database) != db_hash:
            raise RuntimeError("sealed SQLite fixture changed")
        result["passed"] = True
    finally:
        result["finished_at_utc"] = datetime.now(timezone.utc).isoformat()
        (options.output / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        docker("network", "rm", network, check=False)


if __name__ == "__main__":
    main()
