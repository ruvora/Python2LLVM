"""Exercise the installed Native service and a CPython TCP reference against PostgreSQL."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, asynccontextmanager
import errno
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
from urllib.parse import quote, urlsplit, urlunsplit
from unittest.mock import patch

import asyncpg

from check_service_integration import cpython_server, raw_response
from check_service_product import build, refused, request, serve, service_fixture
from check_service_safety import build as build_sanitized
from check_v140_async_io import peer


HERE = Path(__file__).resolve().parent
SDK = HERE.parents[2] / "examples/sdk/postgresql"
SOURCE = HERE / "v140_postgresql_app.py"
SCHEMA = """
DROP TABLE IF EXISTS a3_items;
DROP TABLE IF EXISTS a3_total;
CREATE TABLE a3_items(id bigint PRIMARY KEY, label text NOT NULL, active boolean NOT NULL, payload bytea NOT NULL, opt bigint);
CREATE TABLE a3_total(total bigint NOT NULL);
INSERT INTO a3_total VALUES (0);
"""
TEST_NAME = "python2llvm-pg-fixture"
LOCK = 74140


@asynccontextmanager
async def connect(dsn):
    connection = await asyncpg.connect(dsn, timeout=3)
    try:
        yield connection
    finally:
        await connection.close()


def configure(dsn, *, name=TEST_NAME):
    address = urlsplit(dsn)
    query = address.query + ("&" if address.query else "") + f"application_name={name}"
    return urlunsplit(address._replace(query=query))


async def reset(dsn):
    async with connect(dsn) as connection:
        await connection.execute(SCHEMA)


async def snapshot(dsn):
    async with connect(dsn) as connection:
        items = await connection.fetch("SELECT id,label,active,encode(payload,'hex') AS payload,opt FROM a3_items ORDER BY id")
        return {"items": [dict(item) for item in items], "total": await connection.fetchval("SELECT total FROM a3_total")}


async def wait_for(connection, sql, expected, *parameters):
    async with asyncio.timeout(8):
        while await connection.fetchval(sql, *parameters) != expected:
            await asyncio.sleep(0.01)


def rest(port):
    cases = (
        ("GET", "/count", 200, 0),
        ("POST", "/put/1?label=" + quote("élan 한 🚀") + "&active=false", 200, 1),
        ("GET", "/items/1", 200, {"label": "élan 한 🚀", "active": False, "size": 3, "first": 255, "null": True}),
        ("POST", "/update/1?label=updated&opt=42", 200, 1),
        ("GET", "/items/1", 200, {"label": "updated", "active": False, "size": 3, "first": 255, "null": False}),
        ("POST", "/update/1?label=nullable", 200, 1),
        ("POST", "/put/2?label=" + quote("x', true); DELETE FROM a3_items; --"), 200, 1),
        ("DELETE", "/items/2", 200, 1),
        ("POST", "/tx/3?keep=false", 200, 1),
        ("POST", "/tx/4", 200, 1),
        ("POST", "/bad/5", 500, None),
        ("POST", "/bad/6?constraint=true", 500, None),
        ("GET", "/deadline", 500, None),
        ("GET", "/count", 200, 2),
    )
    observed = []
    for method, target, status, expected in cases:
        wire = raw_response(port, method, target)
        assert wire[0] == status, (target, wire)
        if expected is not None:
            assert json.loads(wire[2]) == expected, (target, wire)
        observed.append(wire)
    with ThreadPoolExecutor(max_workers=6) as workers:
        increments = list(workers.map(lambda _: request(port, "POST", "/increment", 200), range(12)))
    assert sorted(increments) == list(range(1, 13)), increments
    return observed


def send_pending(port, method, target):
    client = socket.create_connection(("127.0.0.1", port), timeout=3)
    client.sendall(f"{method} {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".encode())
    return client


async def cancellation(port, dsn):
    active = """SELECT count(*) FROM pg_stat_activity
                  WHERE application_name=$1 AND state='active' AND query LIKE $2"""
    sessions = "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1"
    async with connect(dsn) as observer:
        await observer.execute("SELECT pg_advisory_lock($1)", LOCK)
        try:
            with send_pending(port, "GET", "/hold/1") as reading, send_pending(port, "POST", "/cancel-write/7") as writing:
                await wait_for(observer, active, 1, TEST_NAME, "%a3 hold%")
                await wait_for(observer, active, 1, TEST_NAME, "%a3 write%")
                assert await observer.fetchval(sessions, TEST_NAME) == 2
                assert await asyncio.to_thread(request, port, "GET", "/health", 200) == 1
                assert (await asyncio.to_thread(raw_response, port, "GET", "/short-acquire"))[0] == 500
                with send_pending(port, "GET", "/hold/8") as waiting:
                    waiting.settimeout(0.15)
                    try:
                        outcome = await asyncio.to_thread(waiting.recv, 1)
                    except TimeoutError:
                        pass
                    else:
                        raise AssertionError(f"the queued request completed early: {outcome!r}")
                    assert await observer.fetchval(sessions, TEST_NAME) == 2
                    for client in (waiting, reading, writing):
                        client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                        client.close()
                await wait_for(observer, active, 0, TEST_NAME, "%a3 hold%")
                await wait_for(observer, active, 0, TEST_NAME, "%a3 write%")
                assert await observer.fetchval("SELECT count(*) FROM a3_items WHERE id=7") == 0
        finally:
            await observer.execute("SELECT pg_advisory_unlock($1)", LOCK)
    assert await asyncio.to_thread(request, port, "GET", "/count", 200) == 2


async def cancelled_table_lock(port, dsn):
    blocked = """SELECT count(*) FROM pg_stat_activity AS activity JOIN pg_locks AS waiting
                 ON activity.pid = waiting.pid
                 WHERE activity.application_name=$1 AND waiting.relation='a3_items'::regclass
                 AND NOT waiting.granted"""
    async with connect(dsn) as holder, connect(dsn) as observer:
        async with holder.transaction():
            await holder.execute("LOCK TABLE a3_items IN ACCESS EXCLUSIVE MODE")
            with send_pending(port, "POST", "/put/77?label=cancelled") as client:
                await wait_for(observer, blocked, 1, TEST_NAME)
                client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                client.close()
                await wait_for(observer, blocked, 0, TEST_NAME)
        assert await observer.fetchval("SELECT count(*) FROM a3_items WHERE id=77") == 0
    assert await asyncio.to_thread(request, port, "GET", "/count", 200) == 2


async def shutdown_pending(executable, dsn):
    async with connect(dsn) as observer:
        await observer.execute("SELECT pg_advisory_lock($1)", LOCK)
        context = serve(executable, forbidden_diagnostic="Sanitizer")
        port = await asyncio.to_thread(context.__enter__)
        client = send_pending(port, "POST", "/cancel-write/8")
        try:
            await wait_for(observer, """SELECT count(*) FROM pg_stat_activity
                WHERE application_name=$1 AND state='active' AND query LIKE '%a3 write%'""", 1, TEST_NAME)
        finally:
            try:
                await asyncio.to_thread(context.__exit__, None, None, None)
            finally:
                client.close()
                await observer.execute("SELECT pg_advisory_unlock($1)", LOCK)
        assert await observer.fetchval("SELECT count(*) FROM a3_items WHERE id=8") == 0
    await require_no_sessions(dsn)


def process_sample(executable=None):
    app = None
    postgres = {}
    for process in Path("/proc").iterdir():
        if not process.name.isdigit():
            continue
        try:
            state = (process / "stat").read_text().rsplit(")", 1)[1].split()
            status = (process / "status").read_text().splitlines()
            memory = {line.split(":")[0]: int(line.split()[1]) for line in status
                      if line.startswith(("VmRSS:", "VmHWM:"))}
            if not memory:
                continue
            item = (int(state[11]) + int(state[12]), memory["VmRSS"], memory["VmHWM"])
            if (process / "comm").read_text().strip() == "postgres":
                postgres[process.name] = item
            elif executable is None:
                args = (process / "cmdline").read_bytes().split(b"\0")
                if b"--reference" in args and b"reference:reference" in args:
                    app = item
            elif (process / "exe").resolve() == executable:
                app = item
        except (OSError, IndexError, KeyError, ValueError):
            continue
    assert app is not None and postgres, "the application and PostgreSQL must share the test PID namespace"
    return app, postgres


def representative_cpu(port, executable=None):
    count = 256
    assert request(port, "GET", "/count", 200) == 2
    before, pg_before = process_sample(executable)
    peak = sum(item[1] for item in pg_before.values())
    for index in range(count):
        assert request(port, "GET", "/count", 200) == 2
        if index % 32 == 31:
            _, pg_sample = process_sample(executable)
            peak = max(peak, sum(item[1] for item in pg_sample.values()))
    after, pg_after = process_sample(executable)
    assert pg_before.keys() == pg_after.keys(), "database PID changed during the representative sample"
    ticks = os.sysconf("SC_CLK_TCK")
    return {
        "requests": count,
        "app_cpu_ms": (after[0] - before[0]) * 1000 / ticks,
        "app_high_water_rss_kib": after[2],
        "postgres_cpu_ms": sum(pg_after[pid][0] - pg_before[pid][0] for pid in pg_before) * 1000 / ticks,
        "postgres_peak_sampled_rss_sum_kib": peak,
    }


LIFESPAN_SOURCE = """
from contextlib import asynccontextmanager
from os import environ
from typing import AsyncIterator

from fastapi import FastAPI
from pyrustc_pg import acquire, begin, close_pool, execute, fetch_int, open_pool

MODE = int(environ["P140_PG_PHASE_MODE"])
ITEM = int(environ["P140_PG_PHASE_ITEM"])


async def blocked(key: int) -> None:
    await acquire(3.0)
    await begin(3.0)
    await execute("INSERT INTO a3_items VALUES ($1,'phase',true,'x'::bytea,7)", 3.0, key)
    await fetch_int("SELECT 1 FROM pg_advisory_xact_lock(74140) /* a3 lifespan */", 60.0)


@asynccontextmanager
async def lifespan(app: FastAPI) -> AsyncIterator[None]:
    await open_pool("P140_POSTGRES", 2, 3.0)
    if MODE == 1:
        await blocked(ITEM + 100)
    elif MODE == 2:
        await acquire(3.0)
        await begin(3.0)
        await execute("INSERT INTO a3_items VALUES ($1,'phase',true,'x'::bytea,7)", 3.0, ITEM + 100)
        await execute("INSERT INTO a3_items VALUES (", 3.0)
    try:
        yield
    finally:
        if MODE == 3:
            await blocked(ITEM + 100)
        await close_pool(3.0)


app = FastAPI(openapi_url=None, lifespan=lifespan)


@app.get("/")
async def health() -> int:
    return 1
"""


def require_closed_port(port):
    with socket.socket() as probe:
        probe.settimeout(1)
        assert probe.connect_ex(("127.0.0.1", port)) == errno.ECONNREFUSED, port


async def lifespan_case(executable, dsn, name, port, mode, item, expected):
    app_name = f"{TEST_NAME}-{name}"
    process = await asyncio.create_subprocess_exec(
        executable, "--listen", f"127.0.0.1:{port}",
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        env={
            **os.environ,
            "P140_POSTGRES": configure(dsn, name=app_name),
            "P140_PG_PHASE_MODE": str(mode),
            "P140_PG_PHASE_ITEM": str(item),
        },
    )
    try:
        async with connect(dsn) as observer:
            if mode == 3:
                async with asyncio.timeout(8):
                    while True:
                        try:
                            assert await asyncio.to_thread(request, port, "GET", "/", 200) == 1
                            break
                        except ConnectionRefusedError:
                            if process.returncode is not None:
                                raise AssertionError(await process.stderr.read())
                            await asyncio.sleep(0.01)
                process.terminate()
            if mode != 2:
                await wait_for(observer, """SELECT count(*) FROM pg_stat_activity
                    WHERE application_name=$1 AND state='active' AND wait_event_type='Lock'
                      AND query LIKE '%a3 lifespan%'""", 1, app_name)
                require_closed_port(port)
            if name == "startup-signal":
                process.terminate()
            _, diagnostic = await asyncio.wait_for(process.communicate(), timeout=38)
            assert process.returncode == 3 and expected in diagnostic, (name, process.returncode, diagnostic)
            assert b"Sanitizer" not in diagnostic, diagnostic
            assert (b"listening" in diagnostic) == (mode == 3), diagnostic
            require_closed_port(port)
            # The observer still holds the advisory lock. A stranded query or
            # transaction cannot escape detection by completing after unlock.
            await wait_for(observer, "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1", 0, app_name)
            assert await observer.fetchval("SELECT count(*) FROM a3_items WHERE id=$1", item + 100) == 0
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


async def lifespan_cleanup(executable, dsn):
    cases = (
        ("startup-signal", 1, b"startup cancelled"),
        ("startup-timeout", 1, b"Startup deadline expired"),
        ("startup-failure", 2, b"Native lifespan failed (24)"),
        ("shutdown-timeout", 3, b"Shutdown deadline expired"),
    )
    with ExitStack() as stack:
        ports = []
        for _ in cases:
            reserved = stack.enter_context(socket.socket())
            reserved.bind(("127.0.0.1", 0))
            ports.append(reserved.getsockname()[1])
    async with connect(dsn) as locking:
        await locking.execute("SELECT pg_advisory_lock($1)", LOCK)
        async with asyncio.TaskGroup() as group:
            for item, ((name, mode, expected), port) in enumerate(zip(cases, ports, strict=True), start=1):
                group.create_task(lifespan_case(executable, dsn, name, port, mode, item, expected))
    print("v1.4 PostgreSQL lifespan: SIGTERM and both deadlines drained DB work before exit with the lock held")


async def close_stream(writer):
    writer.close()
    try:
        await writer.wait_closed()
    except (ConnectionError, BrokenPipeError):
        pass


async def commit_reply_loss(executable, dsn):
    """Forward the real database exchange and drop an acknowledged COMMIT reply."""
    backend = urlsplit(dsn)
    dropped = asyncio.Event()

    async def proxy(client, local):
        flags = asyncio.Event()
        upstream, remote = await asyncio.open_connection(backend.hostname, backend.port)

        async def client_messages():
            length_bytes = await client.readexactly(4)
            length = int.from_bytes(length_bytes, "big")
            remote.write(length_bytes + await client.readexactly(length - 4))
            await remote.drain()
            while True:
                header = await client.readexactly(5)
                body = await client.readexactly(int.from_bytes(header[1:], "big") - 4)
                if header[:1] == b"Q" and body == b"COMMIT\0" and not dropped.is_set():
                    flags.set()
                remote.write(header + body)
                await remote.drain()

        async def backend_messages():
            while True:
                header = await upstream.readexactly(5)
                body = await upstream.readexactly(int.from_bytes(header[1:], "big") - 4)
                if flags.is_set():
                    if header[:1] == b"C":
                        assert body == b"COMMIT\0", body
                        dropped.set()
                        return
                else:
                    local.write(header + body)
                    await local.drain()

        tasks = [asyncio.create_task(client_messages()), asyncio.create_task(backend_messages())]
        try:
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            await asyncio.gather(close_stream(local), close_stream(remote))

    server = await asyncio.start_server(proxy, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    proxied = urlunsplit(backend._replace(netloc=backend.netloc.rsplit(":", 1)[0] + f":{port}"))

    def request_commit():
        with patch.dict(os.environ, {"P140_POSTGRES": configure(proxied)}):
            with serve(executable, forbidden_diagnostic="Sanitizer") as endpoint:
                response = request(endpoint, "POST", "/tx/9", 500)
                assert response == {"detail": "PostgreSQL commit outcome is unknown"}, response
                assert request(endpoint, "GET", "/count", 200) == 3

    async with server:
        await asyncio.to_thread(request_commit)
    assert dropped.is_set()
    async with connect(dsn) as connection:
        assert await connection.fetchval("SELECT count(*) FROM a3_items WHERE id=9") == 1


def startup_rejection(executable, dsn):
    address = urlsplit(dsn)
    auth_error = urlunsplit(address._replace(netloc=f"postgres:incorrect-pass@{address.hostname}:{address.port}"))
    def reject(source, fault):
        result = subprocess.run(
            [executable, "--listen", "127.0.0.1:0"], capture_output=True, timeout=6,
            env={**os.environ, "P140_POSTGRES": source},
        )
        assert result.returncode == 3 and f"Native lifespan failed ({fault})".encode() in result.stderr, result.stderr
        assert b"incorrect-pass" not in result.stderr and b"listening" not in result.stderr, result.stderr

    def at_port(port):
        return urlunsplit(address._replace(netloc=address.netloc.rsplit(":", 1)[0] + f":{port}"))

    def stall_authentication(connection):
        # Receive the startup frame without replying, then observe timeout closure.
        assert connection.recv(4096)
        while connection.recv(4096):
            pass

    reject(auth_error, 23)
    with socket.socket() as unserved:
        unserved.bind(("127.0.0.1", 0))
        reject(at_port(unserved.getsockname()[1]), 23)
    with peer(stall_authentication) as stalled:
        reject(at_port(stalled), 22)


def verify_state(state):
    assert state == {
        "items": [
            {"id": 1, "label": "nullable", "active": False, "payload": "00ff80", "opt": None},
            {"id": 4, "label": "transaction", "active": True, "payload": "78", "opt": 7},
        ],
        "total": 12,
    }, state


async def require_no_sessions(dsn):
    async with connect(dsn) as connection:
        await wait_for(connection, "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1", 0, TEST_NAME)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--resource-receipt", type=Path)
    options = parser.parse_args()
    dsn = os.environ["P140_POSTGRES_REFERENCE"]
    with tempfile.TemporaryDirectory(prefix="v140-postgresql-") as temp:
        root = Path(temp)
        source, project = service_fixture(root / "fixture", SOURCE.read_text())
        output = options.output or root / "postgresql.elf"
        _, lifespan_project = service_fixture(root / "lifespan", LIFESPAN_SOURCE)
        lifespan_elf = root / "lifespan.elf"
        if options.cli:
            build(options.cli, project, output)
            build(options.cli, lifespan_project, lifespan_elf)
            original = source.read_text()
            try:
                source.write_text(original.replace("await acquire(2.0)", 'await acquire("wrong")', 1))
                refused(options.cli, project, output, "incorrect arguments for the typed Native service operation")
            finally:
                source.write_text(original)
        else:
            assert options.compiler and options.host
            injected = root / "allocation-failure.elf"
            build_sanitized(options.compiler, options.host, project.parent, "main", "app", "preserve", output,
                            fault_output=injected, fault_route=2, fault_after=1)
            build_sanitized(options.compiler, options.host, lifespan_project.parent, "main", "app", "preserve",
                            lifespan_elf)

        asyncio.run(reset(dsn))
        entry = "from main import app\nfrom pyrustc_pg import reference_app\nreference = reference_app(app)\n"
        (project.parent / "reference.py").write_text(entry)
        with patch.dict(os.environ, {"P140_POSTGRES": configure(dsn), "PYTHONPATH": str(SDK)}):
            with cpython_server(project.parent, "reference:reference") as port:
                expected = rest(port)
                if options.resource_receipt:
                    reference_sample = representative_cpu(port)
            verify_state(asyncio.run(snapshot(dsn)))
            asyncio.run(require_no_sessions(dsn))
            asyncio.run(reset(dsn))
            with serve(output, forbidden_diagnostic="Sanitizer") as port:
                assert rest(port) == expected
                if options.resource_receipt:
                    native_sample = representative_cpu(port, output.resolve())
                asyncio.run(cancellation(port, dsn))
                asyncio.run(cancelled_table_lock(port, dsn))
            verify_state(asyncio.run(snapshot(dsn)))
            asyncio.run(require_no_sessions(dsn))
            startup_rejection(output, dsn)
            asyncio.run(shutdown_pending(output, dsn))
            asyncio.run(lifespan_cleanup(lifespan_elf, dsn))

            if not options.cli:
                with serve(injected, forbidden_diagnostic="Sanitizer") as port:
                    assert raw_response(port, "GET", "/items/1")[0] == 500
                    assert request(port, "GET", "/items/1", 200)["label"] == "nullable"
                asyncio.run(require_no_sessions(dsn))
            asyncio.run(commit_reply_loss(output, dsn))
            asyncio.run(require_no_sessions(dsn))
        if options.resource_receipt:
            options.resource_receipt.write_text(json.dumps(
                {"cpython": reference_sample, "native": native_sample}, indent=2,
            ) + "\n")
    print("v1.4 PostgreSQL: 14 TCP matches, typed CRUD, concurrent writes, bounded leases, cancellation and reconnect")
    print("v1.4 PostgreSQL: committed write retained exactly once after its acknowledgement was lost")


if __name__ == "__main__":
    main()
