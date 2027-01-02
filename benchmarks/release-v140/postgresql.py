"""Compare the frozen PostgreSQL users service with an equivalent Rust implementation."""
from argparse import ArgumentParser
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import asynccontextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
from threading import Barrier
import time


from harness import digest, dump, load, peak_rss, process_clock, server

DSN = "postgresql://postgres@127.0.0.1/postgres"
HERE = Path(__file__).resolve().parent
IMAGE = "postgres@sha256:b05ed042e6779f57c6a9b67eb475035c254a7ac8b6dfb1280491aa5bd83da3b8"
INITIAL_CANDIDATE = Path("/build/v140-r1/candidate")
RUST = Path("/build/v140-r1/rust-control/release/postgresql-release-control")
CPU_APP, CPU_CLIENT, CPU_DATABASE = 4, 6, 8
GATES = {
    "cpu": ("app_cpu_ns", "rust", "native", .90, True),
    "rss": ("app_rss_kib", "native", "rust", 1.20, False),
    "p95": ("p95_ns", "native", "rust", 1.20, False),
    "throughput": ("throughput_rps", "native", "rust", .90, True),
}
SEED = tuple((f"Seed {index}", f"seed-{index:03}@example.org") for index in range(128))


def prepare(output, candidate):
    freeze = candidate / "freeze.json"
    contract = {
        "candidate": digest(freeze),
        "candidate_receipt": str(freeze),
        "driver": digest(__file__),
        "harness_files": {name: digest(HERE / name) for name in
                          ("score_postgresql.py", "db_partition.py", "run_postgresql.ps1")},
        "programs": {role: {"path": str(path), "sha256": digest(path)}
                     for role, path in (("native", candidate / "postgresql-native"), ("rust", RUST))},
        "rust_sources": {name: digest(HERE / "rust-control" / name)
                         for name in ("Cargo.toml", "Cargo.lock", "src/main.rs")},
        "database_image": IMAGE,
        "database_accounting": {"cpu": "isolated PostgreSQL cgroup cpu.stat usage_usec",
                                "rss": "sampled sum of PostgreSQL process RSS"},
        "postgres_version_num": "170012",
        "seed": SEED,
        "schema": "original migration 001 plus users_email_bench_idx B-tree on email",
        "pool": {"capacity": 10, "checkout": "LIFO, lazy above one warm session",
                 "release": "acknowledged DISCARD ALL before reuse", "write": "autocommit"},
        "cpus": [CPU_APP, CPU_CLIENT, CPU_DATABASE],
        "partition": "4-9",
        "database_limits": {"memory": 4 * 1024 ** 3, "cpu_quota": "max"},
        "app_client_limits": {"memory": 4 * 1024 ** 3, "cpu_quota": "max"},
        "workers": 4,
        "write_every": 4,
        "warmup_requests": 1024,
        "warmup_pause_seconds": 1.1,
        "minimum_application_cpu_ns": 1_000_000_000,
        "throughput_slo_p95_ns": 10_000_000,
        "cpu_phase": {"requests": 32768, "rate": None},
        "latency_phase": {"requests": 8192, "rate": 2048},
        "aa_order": [list(order) for _ in range(4) for order in (("a", "b"), ("b", "a"))],
        "aa_required": 6,
        "aa_cpu_band": [1 / 1.05, 1.05],
        "aa_latency_band": [1 / 1.20, 1.20],
        "paired_order": [list(order) for _ in range(15)
                         for order in (("native", "rust"), ("rust", "native"))],
        "soak": {"seconds": 1800, "rate": 512, "requests": 921600},
        "gates": GATES,
    }
    if output.exists():
        raise FileExistsError(output)
    dump(output, contract)


def verify_plan(plan):
    assert digest(__file__) == plan["driver"]
    for name, expected in plan["harness_files"].items():
        assert digest(HERE / name) == expected
    assert plan["database_image"] == IMAGE
    assert [CPU_APP, CPU_CLIENT, CPU_DATABASE] == plan["cpus"]
    assert plan["candidate"] == digest(plan["candidate_receipt"])
    for asset in plan["programs"].values():
        assert digest(asset["path"]) == asset["sha256"]
    for name, expected in plan["rust_sources"].items():
        assert digest(HERE / "rust-control" / name) == expected


def command(plan, role):
    binary = plan["programs"][role]["path"]
    address = "127.0.0.1:{port}"
    return [binary, "--listen", address] if role == "native" else [binary, address]


@asynccontextmanager
async def connect():
    import asyncpg

    connection = await asyncpg.connect(DSN, timeout=3)
    try:
        yield connection
    finally:
        await connection.close()


async def database(plan, *, reset=False, index=False):
    async with connect() as db:
        assert await db.fetchval("SHOW server_version_num") == plan["postgres_version_num"]
        if index:
            assert await db.fetchval("SELECT count(*) FROM schema_migrations WHERE version=1") == 1
            await db.execute("CREATE INDEX IF NOT EXISTS users_email_bench_idx ON users (email)")
        if reset:
            async with db.transaction():
                await db.execute("TRUNCATE users")
                await db.executemany("INSERT INTO users (name, email) VALUES ($1, $2)", plan["seed"])
                await db.execute("ANALYZE users")
        if not reset and not index:
            return [tuple(record.values()) for record in await db.fetch("SELECT name,email FROM users ORDER BY email")]


async def no_sessions():
    async with connect() as db:
        peers = await db.fetchval(
            "SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend' AND pid<>pg_backend_pid()"
        )
        assert peers == 0, peers


def db_sample():
    assert Path("/proc/1/comm").read_text().strip() == "postgres"
    child = Path("/proc/1/cgroup").read_text().strip().removeprefix("0::/")
    cgroup = Path("/sys/fs/cgroup") / child
    assert cgroup.is_relative_to("/sys/fs/cgroup/pyrustc-v140-postgresql")
    counters = dict(line.split() for line in (cgroup / "cpu.stat").read_text().splitlines())
    sum_rss = 0
    pids = []
    for process in Path("/proc").iterdir():
        if not process.name.isdigit():
            continue
        try:
            if (process / "comm").read_text().strip() != "postgres":
                continue
            status = (process / "status").read_text().splitlines()
            rss = next((int(line.split()[1]) for line in status if line.startswith("VmRSS:")), 0)
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        sum_rss += rss
        pids.append(int(process.name))
    assert pids, "PostgreSQL PID namespace unavailable"
    return int(counters["usage_usec"]) * 1000, sum_rss, sorted(pids)


def request(index, phase, write_every):
    if index % write_every == 0:
        email = f"{phase}-{index:08}@example.org"
        value = {"name": f"Write {index} 한", "email": email}
        return "POST", "/users/", json.dumps(value, ensure_ascii=False).encode(), b"null", tuple(value.values())
    name, email = SEED[index % len(SEED)]
    expected = json.dumps({"name": name, "email": email}, separators=(",", ":")).encode()
    return "GET", f"/users/{email}", None, expected, None


def traffic(port, count, rate, phase, plan, *, app_pid=None):
    workers = plan["workers"]
    start = Barrier(workers + 1)
    finish = Barrier(workers + 1)
    launch = [0]

    def lane(bit):
        with_connection = HTTPConnection("127.0.0.1", port, timeout=5)
        timings, measured_db_rss = [], []
        start.wait(timeout=10)
        try:
            for index in range(bit, count, workers):
                if rate:
                    due = launch[0] + index * 1_000_000_000 // rate
                    wait = due - time.perf_counter_ns()
                    if wait > 0:
                        time.sleep(wait / 1e9)
                else:
                    due = time.perf_counter_ns()
                method, path, body, expected, _ = request(index, phase, plan["write_every"])
                headers = {"Content-Type": "application/json"} if body is not None else {}
                with_connection.request(method, path, body, headers)
                response = with_connection.getresponse()
                actual = response.read()
                duration = time.perf_counter_ns() - due
                assert (response.status, response.getheader("content-type"), actual) == (
                    200, "application/json", expected
                ), (method, path, response.status, actual)
                timings.append(duration)
                if app_pid is not None and bit == 0 and len(timings) % 256 == 0:
                    measured_db_rss.append(db_sample()[1])
        finally:
            with_connection.close()
            finish.wait(timeout=12)
        return timings, measured_db_rss

    with ThreadPoolExecutor(max_workers=workers) as pool:
        lanes = [pool.submit(lane, bit) for bit in range(workers)]
        if app_pid is not None:
            clock = process_clock(app_pid)
            pg_start = db_sample()
            app_start = time.clock_gettime_ns(clock)
        launch[0] = time.perf_counter_ns() + 5_000_000
        start.wait(timeout=10)
        # High-count campaigns are allowed to take their scheduled time.
        finish.wait(timeout=(count / rate if rate else count / 50) + 20)
        ended = time.perf_counter_ns()
        if app_pid is not None:
            app_stop = time.clock_gettime_ns(clock)
            pg_end = db_sample()
        samples = [future.result() for future in lanes]
    latencies = [value for times, _ in samples for value in times]
    assert len(latencies) == count
    latencies_sorted = sorted(latencies)
    stats = {"requests": count, "wall_ns": ended - launch[0],
             "p95_ns": latencies_sorted[(95 * count + 99) // 100 - 1], "latencies_ns": latencies}
    if app_pid is not None:
        pg_rss = [pg_start[1], pg_end[1], *(v for _, rss in samples for v in rss)]
        stats.update(app_cpu_ns=app_stop - app_start, app_rss_kib=peak_rss(app_pid),
                     postgres_cpu_ns=pg_end[0] - pg_start[0],
                     postgres_peak_sampled_aggregate_rss_kib=max(pg_rss))
    return stats


def sample(plan, role, condition, folder, label):
    count = condition["requests"]
    warmup = plan["warmup_requests"]
    log = folder / f"{label}.log"
    asyncio.run(database(plan, reset=True))
    with server(command(plan, role), log, CPU_APP) as (port, pid):
        traffic(port, warmup, None, "warm", plan)
        time.sleep(plan["warmup_pause_seconds"])
        observed = traffic(port, count, condition["rate"], "measured", plan, app_pid=pid)
    asyncio.run(no_sessions())
    actual = asyncio.run(database(plan))
    expected = [*SEED]
    for phase, size in (("warm", warmup), ("measured", count)):
        expected.extend(request(i, phase, plan["write_every"])[4]
                        for i in range(0, size, plan["write_every"]))
    assert actual == sorted(expected, key=lambda row: row[1]), (label, len(actual), len(expected))
    observed["final_database_rows"] = len(actual)
    return observed


def run(plan_path, folder, mode):
    plan = load(plan_path)
    verify_plan(plan)
    assert os.sched_getaffinity(0) == {CPU_APP, CPU_CLIENT}
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    for pid in db_sample()[2]:
        assert os.sched_getaffinity(pid) == {CPU_DATABASE}
    os.sched_setaffinity(0, {CPU_CLIENT})
    folder.mkdir()
    with server(command(plan, "native"), folder / "schema.log", CPU_APP):
        asyncio.run(database(plan, index=True))
    asyncio.run(no_sessions())
    if mode in {"smoke", "soak"}:
        if mode == "smoke":
            rows = {role: sample(plan, role, {"requests": 64, "rate": 128}, folder, role)
                    for role in ("native", "rust")}
            assert rows["native"]["final_database_rows"] == rows["rust"]["final_database_rows"]
        else:
            rows = {"native": sample(plan, "native", plan["soak"], folder, "native")}
            assert rows["native"]["wall_ns"] >= 1_799_000_000_000
        for row in rows.values():
            row.pop("latencies_ns")
        dump(folder / "results.json", {"mode": mode, "plan": digest(plan_path), "results": rows})
        return
    from score_postgresql import score
    score(plan, plan_path, folder)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "smoke", "score", "soak"))
    parser.add_argument("plan", type=Path)
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--candidate", type=Path, default=INITIAL_CANDIDATE)
    args = parser.parse_args()
    if args.mode == "prepare":
        prepare(args.plan, args.candidate.resolve())
    else:
        run(args.plan, args.output, args.mode)
