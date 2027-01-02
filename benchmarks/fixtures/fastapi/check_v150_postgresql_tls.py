"""Check PostgreSQL verified TLS, typed scalars and the original asyncpg app."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import subprocess
import tempfile
from unittest.mock import patch
from urllib.parse import urlsplit, urlunsplit

import asyncpg

from capture_v140_postgresql_reference import CASES, database_receipt
from check_service_integration import cpython_server, raw_response
from check_service_product import build, refused, request, serve, service_fixture
from check_service_safety import build as build_sanitized
from check_v120_adoption import cached, digest, export
from check_v140_async_io import peer
from check_v140_postgresql import (
    LIFESPAN_SOURCE, SOURCE, cancellation, configure, lifespan_cleanup, require_no_sessions, reset, rest, snapshot,
    verify_state, cancelled_table_lock, close_stream, wait_for,
)
from check_v140_postgresql_adoption import MANIFEST, REVISION, inputs, migration_stamps, original_database, verify_shutdown


SCALAR_ROUTES = """
from src.commons.postgres import database

@users_router.get("/probe/scalar-first")
async def scalar_first() -> int:
    async with database.pool.acquire() as conn:
        value: int | None = await conn.fetchval(
            "SELECT $1::bigint / (2 - n), n FROM generate_series(1, 3) AS n", 8
        )
        if value is None:
            return 0
        return value

@users_router.get("/probe/scalar-first-transaction")
async def scalar_first_transaction() -> int:
    async with database.pool.acquire() as conn:
        async with conn.transaction():
            first: int | None = await conn.fetchval(
                "SELECT $1::bigint / (2 - n) FROM generate_series(1, 3) AS n", 8
            )
            next_value: int | None = await conn.fetchval("SELECT 11::bigint")
        if first is None:
            return 0
        if next_value is None:
            return 0
        return first + next_value

@users_router.get("/probe/scalar-first-effect")
async def scalar_first_effect() -> int:
    async with database.pool.acquire() as conn:
        value: int | None = await conn.fetchval(
            "SELECT nextval('a2_fetchval_effect'), n FROM generate_series(1, 3) AS n"
        )
        if value is None:
            return 0
        return value

@users_router.get("/probe/scalar-empty")
async def scalar_empty() -> bool:
    async with database.pool.acquire() as conn:
        value: int | None = await conn.fetchval("SELECT 1::bigint WHERE false")
        return value is None

@users_router.get("/probe/scalar-bool")
async def scalar_bool() -> bool:
    async with database.pool.acquire() as conn:
        value: bool | None = await conn.fetchval("SELECT false")
        return value is not None

@users_router.get("/probe/scalar-int")
async def scalar_int() -> int:
    async with database.pool.acquire() as conn:
        value: int | None = await conn.fetchval("SELECT '-9223372036854775808'::bigint")
        if value is None:
            return 1
        return value

@users_router.get("/probe/scalar-json")
async def scalar_json() -> str:
    async with database.pool.acquire() as conn:
        value: str | None = await conn.fetchval("SELECT $1::json", '  {"n": 9007199254740993}  ')
        if value is None:
            return "missing"
        return value

@users_router.get("/probe/scalar-jsonb")
async def scalar_jsonb() -> str:
    async with database.pool.acquire() as conn:
        value: str | None = await conn.fetchval("SELECT $1::jsonb", '{"z": 1, "a": null}')
        if value is None:
            return "missing"
        return value

@users_router.get("/probe/scalar-json-null")
async def scalar_json_null() -> str:
    async with database.pool.acquire() as conn:
        value: str | None = await conn.fetchval("SELECT 'null'::jsonb")
        if value is None:
            return "missing"
        return value

@users_router.get("/probe/scalar-sql-null")
async def scalar_sql_null() -> bool:
    async with database.pool.acquire() as conn:
        value: str | None = await conn.fetchval("SELECT NULL::jsonb")
        return value is None

@users_router.get("/probe/session-tls")
async def session_tls() -> bool:
    async with database.pool.acquire() as conn:
        value: bool | None = await conn.fetchval("SELECT ssl FROM pg_stat_ssl WHERE pid=pg_backend_pid()")
        if value is None:
            return False
        return value
"""


def capture(port):
    return [raw_response(port, *case) for case in CASES]


async def observer():
    return await asyncpg.connect("postgresql://postgres@localhost/postgres")


async def scalar_sequence(*, reset):
    connection = await observer()
    try:
        if reset:
            await connection.execute("CREATE SEQUENCE IF NOT EXISTS a2_fetchval_effect")
            await connection.execute("ALTER SEQUENCE a2_fetchval_effect RESTART WITH 1")
        else:
            assert await connection.fetchval("SELECT last_value FROM a2_fetchval_effect") == 1
    finally:
        await connection.close()


async def clean():
    connection = await observer()
    try:
        await connection.execute("DROP TABLE IF EXISTS users, schema_migrations CASCADE")
    finally:
        await connection.close()


async def verified_sessions(*, terminate=False):
    connection = await observer()
    try:
        rows = await connection.fetch("""
            SELECT a.pid, s.ssl FROM pg_stat_activity a JOIN pg_stat_ssl s USING (pid)
            WHERE a.datname = current_database() AND a.pid <> pg_backend_pid()
              AND a.backend_type = 'client backend'
        """)
        assert rows and all(row["ssl"] for row in rows), rows
        if terminate:
            for row in rows:
                assert await connection.fetchval("SELECT pg_terminate_backend($1, 5000)", row["pid"])
    finally:
        await connection.close()


def refuse_ssl(socket):
    # PostgreSQL's server reply to SSLRequest on a server with TLS disabled.
    assert socket.makefile("rb").read(8) == bytes.fromhex("0000000804d2162f")
    socket.sendall(b"N")
    assert socket.recv(1) == b"", "the client sent a plaintext startup message"


def reject(executable, **overrides):
    env = {**os.environ, **overrides}
    result = subprocess.run([executable, "--listen", "127.0.0.1:0"], env=env, capture_output=True, timeout=15)
    assert result.returncode == 3, result
    assert b"Native lifespan failed (23)" in result.stderr and b"listening" not in result.stderr, result
    assert os.environ["PGPASSWORD"].encode() not in result.stderr, result


async def lost_tls_commit_reply(executable, dsn):
    # Observe the isolated server through a separate connection. The relay
    # copies encrypted bytes and can withhold a reply without parsing TLS.
    address = urlsplit(dsn)
    withhold = asyncio.Event()
    received = asyncio.Event()
    disconnect = asyncio.Event()
    tasks = set()

    async def relay(client, local):
        task = asyncio.current_task()
        tasks.add(task)
        upstream, remote = await asyncio.open_connection(address.hostname, address.port)
        try:
            async def copy(source, destination, response=False):
                while data := await source.read(16384):
                    if response and withhold.is_set() and not received.is_set():
                        received.set()
                        await disconnect.wait()
                        return
                    destination.write(data)
                    await destination.drain()

            async with asyncio.TaskGroup() as group:
                outbound = group.create_task(copy(client, remote))
                inbound = group.create_task(copy(upstream, local, response=True))
                _, pending = await asyncio.wait((outbound, inbound), return_when=asyncio.FIRST_COMPLETED)
                for pending_task in pending:
                    pending_task.cancel()
        finally:
            await asyncio.gather(close_stream(local), close_stream(remote))
            tasks.discard(task)

    server = await asyncio.start_server(relay, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    proxied = urlunsplit(address._replace(netloc=address.netloc.rsplit(":", 1)[0] + f":{port}"))

    def run():
        with patch.dict(os.environ, {"P140_POSTGRES": configure(proxied, name="a2-tls-commit-relay")}):
            with serve(executable, forbidden_diagnostic="Sanitizer") as endpoint:
                assert request(endpoint, "POST", "/tx/9", 500) == {
                    "detail": "PostgreSQL commit outcome is unknown",
                }
                assert request(endpoint, "GET", "/count", 200) == 3

    lock = 75140
    connection = await observer()
    try:
        await connection.execute("""
            CREATE FUNCTION hold_a2_commit() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                PERFORM pg_advisory_xact_lock(75140);
                RETURN NEW;
            END
            $$;
            CREATE CONSTRAINT TRIGGER hold_a2_commit AFTER INSERT ON a3_items
                DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
                WHEN (NEW.id = 9) EXECUTE FUNCTION hold_a2_commit();
        """)
        await connection.execute("SELECT pg_advisory_lock($1)", lock)
        async with server:
            running = asyncio.create_task(asyncio.to_thread(run))
            try:
                await wait_for(connection, """
                    SELECT count(*) FROM pg_stat_activity
                    WHERE application_name = 'a2-tls-commit-relay'
                      AND query = 'COMMIT' AND wait_event_type = 'Lock'
                """, 1)
                withhold.set()
                await connection.execute("SELECT pg_advisory_unlock($1)", lock)
                await asyncio.wait_for(received.wait(), timeout=5)
                assert await connection.fetchval("SELECT count(*) FROM a3_items WHERE id=9") == 1
            finally:
                disconnect.set()
                await asyncio.wait_for(running, timeout=12)
        assert await connection.fetchval("SELECT count(*) FROM a3_items WHERE id=9") == 1
    finally:
        await connection.close()
        if tasks:
            await asyncio.wait_for(asyncio.gather(*tasks), timeout=5)


def elf_has_tls(path):
    return "rustls::" in subprocess.check_output(["nm", "-C", path], text=True, errors="replace")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--hybrid-cli", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--wrong-ca", type=Path, required=True)
    args = parser.parse_args()
    dsn = os.environ["P150_POSTGRES_REFERENCE"]
    managed = configure(dsn)
    with tempfile.TemporaryDirectory(prefix="v150-postgresql-") as temp:
        work = Path(temp)
        source = work / "upstream"
        export(args.upstream.resolve(), REVISION, source)
        original = inputs(source)
        assert asyncio.run(original_database()) == 0, "the TLS fixture requires a fresh test database"
        with cpython_server(source, "src.main:app") as port:
            reference = capture(port)
            asyncio.run(verified_sessions())
        expected = asyncio.run(database_receipt())
        asyncio.run(clean())
        project = source / "pyrustc.toml"
        project.write_text(MANIFEST.replace("trusted_plaintext", "verified_tls"), encoding="utf-8")
        build(args.cli, project, args.output, host="generalized-postgresql-tls.a")
        assert elf_has_tls(args.output)
        password = os.environ["PGPASSWORD"].encode()
        assert password not in args.output.read_bytes()
        cache = work / "cache"
        cached(args.cli, project, args.output, cache, "miss")
        cached(args.cli, project, args.output, cache, "hit")
        assert all(password not in item.read_bytes() for item in cache.rglob("*") if item.is_file())
        plaintext = work / "plaintext.elf"
        try:
            project.write_text(MANIFEST, encoding="utf-8")
            cached(args.cli, project, plaintext, cache, "miss")
            assert not elf_has_tls(plaintext)
        finally:
            project.write_text(MANIFEST.replace("trusted_plaintext", "verified_tls"), encoding="utf-8")
        assert asyncio.run(original_database()) == 0
        assert {file: checksum for file, checksum in inputs(source).items() if file != project.name} == original
        if args.hybrid_cli:
            hybrid = work / "hybrid.elf"
            build(args.hybrid_cli, project, hybrid, host="generalized-postgresql-tls.a")
            assert hybrid.read_bytes() == args.output.read_bytes(), "Native and Hybrid TLS ELF differ"
        with serve(args.output) as port:
            observed = capture(port)
            asyncio.run(verified_sessions())
            assert observed == reference and len(observed) == 9
        assert asyncio.run(database_receipt()) == expected
        before = asyncio.run(migration_stamps())
        with serve(args.output) as port:
            asyncio.run(verified_sessions(terminate=True))
            assert raw_response(port, *CASES[3])[0] == 200
            asyncio.run(verified_sessions())
        assert asyncio.run(migration_stamps()) == before
        asyncio.run(verify_shutdown())

        reject(args.output, PYRUSTC_POSTGRES_CA_FILE=str(args.wrong_ca))
        reject(args.output, PYRUSTC_POSTGRES_CA_FILE=str(work / "missing.pem"))
        reject(args.output, PGPASSWORD="wrong-password")
        file = next(path for path in source.rglob("*.py") if "users_router = " in path.read_text())
        file.write_text(file.read_text() + SCALAR_ROUTES)
        scalar_cases = {
            "scalar-first": 8, "scalar-first-transaction": 19, "scalar-first-effect": 1,
            "scalar-empty": True, "scalar-bool": True, "scalar-int": -9223372036854775808,
            "scalar-json": '  {"n": 9007199254740993}  ', "scalar-jsonb": '{"a": null, "z": 1}',
            "scalar-json-null": "null", "scalar-sql-null": True, "session-tls": True,
        }

        def scalars(executable):
            asyncio.run(scalar_sequence(reset=True))
            with serve(executable, forbidden_diagnostic="Sanitizer") as port:
                observed_scalars = {path: request(port, "GET", "/users/probe/" + path, 200)
                                    for path in scalar_cases}
                assert observed_scalars == scalar_cases, observed_scalars
            asyncio.run(scalar_sequence(reset=False))

        asyncio.run(scalar_sequence(reset=True))
        with cpython_server(source, "src.main:app") as port:
            reference_scalars = {path: request(port, "GET", "/users/probe/" + path, 200)
                                 for path in scalar_cases}
            assert reference_scalars == scalar_cases, reference_scalars
        asyncio.run(scalar_sequence(reset=False))
        variant = work / "scalars.elf"
        build(args.cli, project, variant, host="generalized-postgresql-tls.a")
        scalars(variant)
        if args.compiler:
            tls_archive = args.cli.resolve().parent / "service/generalized-postgresql-tls.a"
            sanitized = work / "scalars-sanitized.elf"
            fault = work / "scalars-fault.elf"
            build_sanitized(args.compiler, tls_archive, source, "src.main", "app", "preserve", sanitized,
                            postgresql="verified_tls", fault_output=fault, fault_route=3, fault_after=1)
            scalars(sanitized)
            with serve(fault, forbidden_diagnostic="Sanitizer") as port:
                assert raw_response(port, "POST", "/users/bulk",
                                    b'[{"name":"Fault","email":"fault@example.org"}]')[0] == 500
                assert raw_response(port, "GET", "/users/fault@example.org")[2] == b"null"
            asyncio.run(verify_shutdown())

        sdk_root = work / "sdk"
        _, sdk = service_fixture(sdk_root, SOURCE.read_text())
        sdk.write_text(sdk.read_text() + 'postgresql = "verified_tls"\n')
        sdk_elf = work / "sdk.elf"
        build(args.cli, sdk, sdk_elf, host="generalized-postgresql-tls.a")
        reject(sdk_elf, P140_POSTGRES=managed.replace("localhost", "127.0.0.2"))
        reject(sdk_elf, P140_POSTGRES=managed.replace("sslmode=require", "sslmode=disable"))
        with peer(refuse_ssl) as server:
            reject(sdk_elf, P140_POSTGRES=managed.replace("localhost:5432", f"localhost:{server}"))
        asyncio.run(reset(dsn))
        with patch.dict(os.environ, {"P140_POSTGRES": managed}):
            with serve(sdk_elf) as port:
                rest(port)
                asyncio.run(cancellation(port, dsn))
                asyncio.run(cancelled_table_lock(port, dsn))
        verify_state(asyncio.run(snapshot(dsn)))
        asyncio.run(require_no_sessions(dsn))
        asyncio.run(lost_tls_commit_reply(sdk_elf, dsn))

        _, lifespan = service_fixture(work / "lifespan", LIFESPAN_SOURCE)
        lifespan.write_text(lifespan.read_text() + 'postgresql = "verified_tls"\n')
        lifespan_elf = work / "lifespan.elf"
        build(args.cli, lifespan, lifespan_elf, host="generalized-postgresql-tls.a")
        asyncio.run(lifespan_cleanup(lifespan_elf, dsn))

        file.write_text(file.read_text().replace("value: int | None = await conn.fetchval",
                                                "value = await conn.fetchval", 1))
        refused(args.cli, project, variant, "asyncpg fetchval requires an annotated local", source_name=file.name)
        payload = args.cli.resolve().parent / "service"
        for archive in ("generalized.a", "generalized-http.a", "generalized-io.a", "composed.a", "inventory.a"):
            if (payload / archive).is_file():
                assert not elf_has_tls(payload / archive), archive

    if args.receipt:
        args.receipt.write_text(json.dumps({
            "upstream_revision": REVISION, "upstream_http": len(observed), "database": expected,
            "elf_sha256": digest(args.output), "typed_scalar_cases": len(scalar_cases),
            "verified_handshake_and_replacement": True, "failed_policy_cases": 6,
            "tls_commit_reply_loss_and_no_retry": True,
            "native_hybrid_byte_identity": bool(args.hybrid_cli), "sanitizer_and_injection": bool(args.compiler),
            "tls_free_archives_checked": True, "credentials_absent_from_elf_and_cache": True,
        }, indent=2) + "\n", encoding="utf-8")
    print("v1.5.0 PostgreSQL verified TLS: upstream TCP 9/9 and DB, typed scalars, rejection, reconnect and cleanup PASS")


if __name__ == "__main__":
    main()
