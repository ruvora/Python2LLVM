"""Verify the pinned upstream asyncpg application using the installed Native CLI."""
import argparse
import asyncio
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import tempfile

import asyncpg

from capture_v140_postgresql_reference import CASES, DSN, database_receipt
from check_service_integration import raw_response
from check_service_product import build, refused, serve
from check_service_safety import build as build_sanitized
from check_v120_adoption import cached, digest, export, install, invoke


REVISION = "1035628427047e139ac263f4eed9a65387bca3c4"
ROOT = Path(__file__).resolve().parents[3]
REFERENCE = ROOT / "docs/benchmarks/evidence/v1.4.0/a3/independent-reference.json"
MANIFEST = """schema_version = 1

[project]
name = "postgresql-adoption"
kind = "service"
entry = "src.main:app"

[build]
profile = "native"
target = "x86_64-unknown-linux-gnu"

[service]
concurrency = "preserve"
postgresql = "trusted_plaintext"
"""


def inputs(directory):
    return {str(file.relative_to(directory)): sha256(file.read_bytes()).hexdigest()
            for file in directory.rglob("*") if file.is_file()}


async def original_database():
    connection = await asyncpg.connect(DSN)
    try:
        return await connection.fetchval("""
            SELECT count(*) FROM pg_tables WHERE schemaname = 'public'
        """)
    finally:
        await connection.close()


async def migration_stamps():
    connection = await asyncpg.connect(DSN)
    try:
        rows = await connection.fetch("SELECT version, migrated_at FROM schema_migrations ORDER BY version")
        return [(row["version"], row["migrated_at"].isoformat()) for row in rows]
    finally:
        await connection.close()


async def verify_shutdown():
    connection = await asyncpg.connect(DSN)
    try:
        sessions = await connection.fetchval("""
            SELECT count(*) FROM pg_stat_activity
            WHERE datname=current_database() AND pid <> pg_backend_pid()
                AND backend_type = 'client backend'
        """)
        assert sessions == 0, sessions
    finally:
        await connection.close()


def verify_rollback(baseline, candidate, work):
    prefix = work / "rollbacks"
    project = ROOT / "examples/hello/pyrustc.toml"
    previous = work / "before.elf"
    restored = work / "restored.elf"
    version = json.loads((candidate / "payload/release.json").read_text())["version"]
    active = prefix / "bin/pyrustc"
    install(baseline, prefix, "v1.3.0")
    invoke(active, "build", "--project", project, "-o", previous)
    install(candidate, prefix, version)
    install(candidate, prefix, "v1.3.0", rollback=True)
    invoke(active, "build", "--project", project, "-o", restored)
    assert digest(restored) == digest(previous)
    assert invoke(restored).stdout.strip() == "42"
    install(candidate, prefix, version, rollback=True)
    print("Offline v1.3.0 rollback, identical uncached ELF and candidate reactivation PASS")


async def migration_state():
    connection = await asyncpg.connect(DSN)
    try:
        return [row["version"] for row in await connection.fetch(
            "SELECT version FROM schema_migrations ORDER BY version"
        )], await connection.fetchval("SELECT to_regclass('pg_temp_unused_rollback') IS NULL")
    finally:
        await connection.close()


def verify_migration_variants(cli, project, work, migrations):
    earlier = migrations / "002_order.sql"
    later = migrations / "010_order.sql"
    failing = migrations / "011_failure.sql"
    partial = migrations / "003_partial.sql"
    variant = work / "variant.elf"
    # Create the dependent file first. The declared version order establishes
    # its foreign key target before the dependent migration executes.
    later.write_text("CREATE TABLE a4_dependent (parent INTEGER REFERENCES a4_parent(id));\n")
    earlier.write_text("CREATE TABLE a4_parent (id INTEGER PRIMARY KEY);\n")
    partial.write_text("CREATE TABLE pg_temp_unused_rollback (id INTEGER);\n")
    failing.write_text("CREATE TABLE a4_bad (id undefined_migration_type);\n")
    build(cli, project, variant)
    rejected = invoke(variant, "--listen", "127.0.0.1:0", expected=3)
    assert "Native lifespan failed" in rejected.stderr and "listening" not in rejected.stderr, rejected
    assert asyncio.run(migration_state()) == ([1], True), "failed startup left a partially applied migration"
    asyncio.run(verify_shutdown())
    partial.unlink()
    failing.unlink()

    build(cli, project, variant)
    with serve(variant) as port:
        assert raw_response(port, *CASES[3])[0] == 200
    assert asyncio.run(migration_state()) == ([1, 2, 10], True)
    asyncio.run(verify_shutdown())
    earlier.unlink()
    later.unlink()


def verify_static_rejections(cli, project, output):
    checked = 0
    for path in project.parent.rglob("*.py"):
        original = path.read_text()
        variants = []
        if "async def get_user_by_email(email: str)" in original and "\n            return user\n" in original:
            variants = [
                ("async def get_user_by_email(email: str)", "async def get_user_by_email(email: str, database: int = 0)",
                 "cannot rebind PostgreSQL compatibility name"),
                ("return user", "return row", "PostgreSQL result escapes its typed row operation"),
            ]
        if "\n    yield\n    await database.disconnect()\n" in original:
            variants.append((
                "await database.disconnect()", "await database.disconnect()\n    await database.disconnect()",
                "yield must end the acquisition block or appear alone in try/finally",
            ))
        for old, new, diagnostic in variants:
            try:
                path.write_text(original.replace(old, new, 1))
                refused(cli, project, output, diagnostic, source_name=path.name)
                checked += 1
            finally:
                path.write_text(original)
    assert checked == 3, checked


def verify(cli, upstream, output, *, receipt=None, compiler=None, host=None, rollback=None):
    expected = json.loads(REFERENCE.read_text(encoding="utf-8"))
    assert asyncio.run(original_database()) == 0, "adoption proof requires an empty disposable database"
    with tempfile.TemporaryDirectory(prefix="python2llvm-asyncpg-") as directory:
        directory = Path(directory)
        source = directory / "app"
        export(upstream, REVISION, source)
        original = inputs(source)
        project = source / "pyrustc.toml"
        project.write_text(MANIFEST, encoding="utf-8")
        if cli is not None:
            build(cli, project, output)
        else:
            failure = directory / "fail.elf"
            build_sanitized(
                compiler, host, source, "src.main", "app", "preserve", output,
                fault_output=failure, fault_route=3, fault_after=1, postgresql="trusted_plaintext",
            )
        built = sha256(output.read_bytes()).hexdigest()
        assert asyncio.run(original_database()) == 0, "compilation performed a database operation"
        assert {file: checksum for file, checksum in inputs(source).items() if file != project.name} == original
        observed = []
        with serve(output, forbidden_diagnostic="Sanitizer") as port:
            for method, path, body in CASES:
                status, headers, wire = raw_response(port, method, path, body)
                observed.append({"method": method, "path": path, "request": body.decode(),
                                 "status": status, "headers": list(headers), "body": wire.decode()})
        assert len(observed) == len(expected["http"]) == 9
        for actual, reference in zip(observed, expected["http"], strict=True):
            assert actual == reference, (actual, reference)
        asyncio.run(verify_shutdown())
        database = asyncio.run(database_receipt())
        assert database == expected["database"], (database, expected["database"])
        before = asyncio.run(migration_stamps())
        with serve(output, forbidden_diagnostic="Sanitizer") as port:
            assert raw_response(port, *CASES[3])[0] == 200
            assert asyncio.run(migration_stamps()) == before, "startup reapplied a migration"
        asyncio.run(verify_shutdown())

        if cli is None:
            with serve(failure, forbidden_diagnostic="Sanitizer") as port:
                status, _, _ = raw_response(port, "POST", "/users/bulk",
                                           b'[{"name":"Fault","email":"fault@example.org"}]')
                assert status == 500
                assert raw_response(port, "GET", "/users/fault@example.org")[2] == b"null"
                status, _, wire = raw_response(port, "POST", "/users/bulk",
                                               b'[{"name":"Retry","email":"retry@example.org"}]')
                assert (status, wire) == (200, b"null")
                assert raw_response(port, "GET", "/users/retry@example.org")[0] == 200
            asyncio.run(verify_shutdown())
            print("Unchanged upstream asyncpg sanitized TCP 9/9 and partial-input allocation failure PASS")
            return

        cache = directory / "cache"
        cached(cli, project, output, cache, "miss")
        cached(cli, project, output, cache, "hit")
        assert sha256(output.read_bytes()).hexdigest() == built
        migrations = next(path.parent for path in source.rglob("*.sql"))
        added = migrations / "002_cache_recheck.sql"
        added.write_text("CREATE TABLE cache_recheck (id INTEGER);\n", encoding="utf-8")
        cached(cli, project, output, cache, "miss")
        changed = sha256(output.read_bytes()).hexdigest()
        assert changed != built, "migration inventory did not invalidate the cached executable"
        added.write_text("CREATE TABLE cache_recheck (id BIGINT);\n", encoding="utf-8")
        cached(cli, project, output, cache, "miss")
        assert sha256(output.read_bytes()).hexdigest() != changed, "SQL bytes did not invalidate the cache"
        checksum = sha256(output.read_bytes()).hexdigest()
        added.rename(migrations / "invalid.sql")
        results = [
            subprocess.run([cli, verb, "--project", project, *extra], capture_output=True, text=True)
            for verb, extra in (("check", []), ("build", ["-o", output, "--cache-dir", cache]))
        ]
        assert all(result.returncode != 0 and "invalid migration" in result.stderr for result in results)
        assert results[0].stderr == results[1].stderr
        assert sha256(output.read_bytes()).hexdigest() == checksum
        (migrations / "invalid.sql").unlink()
        cached(cli, project, output, cache, "miss")
        cached(cli, project, output, cache, "hit")
        assert sha256(output.read_bytes()).hexdigest() == built, "compiler did not restore the original ELF"
        verify_static_rejections(cli, project, output)
        verify_migration_variants(cli, project, directory, migrations)
        if rollback:
            verify_rollback(*rollback, directory)
        assert {file: checksum for file, checksum in inputs(source).items() if file != project.name} == original
    if receipt:
        receipt.write_text(json.dumps({
            "revision": REVISION, "elf_sha256": built, "startup_migrations": before,
            "http": observed, "database": database, "source_files": original,
            "migration_order_and_failure_rollback": True, "cache_and_elf_preservation": True,
            "installer_rollback": "v1.3.0" if rollback else None,
        }, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print("Unchanged upstream asyncpg Native TCP 9/9, final DB state, restart, ordered migration rollback and cache PASS")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--upstream", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--rollback", type=Path, nargs=2, metavar=("BASELINE", "CANDIDATE"))
    args = parser.parse_args()
    if bool(args.cli) == bool(args.compiler and args.host) or bool(args.compiler) != bool(args.host):
        parser.error("provide either an installed CLI or the sanitizer compiler and host")
    verify(args.cli.resolve() if args.cli else None, args.upstream.resolve(), args.output.resolve(),
           receipt=args.receipt, compiler=args.compiler, host=args.host, rollback=args.rollback)
