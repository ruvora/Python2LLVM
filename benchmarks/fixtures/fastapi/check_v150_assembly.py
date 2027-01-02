"""Verify installed Native app assembly and the runtime PostgreSQL configuration boundary."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from textwrap import indent
from urllib.parse import urlsplit, urlunsplit
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import serve, service_fixture, tcp_request
from check_v120_adoption import cached, digest, invoke
from check_v140_startup import refuse_build, refuse_startup


APP = """\
from os import environ
from fastapi import APIRouter, FastAPI
from pydantic import Field, create_model as schema
from asm_profile import ENABLE_STORE

if ENABLE_STORE:
    Item = schema("Item", value=(int, Field(..., ge=1)), label=(str, "default"))
else:
    Item = schema("Minimal", value=(int, Field(..., ge=1)))

def first() -> int:
    return 1

def store(body: Item) -> Item:
    return body

def create_app():
    app = FastAPI(openapi_url=None)
    app.add_api_route("/first", first)
    if ENABLE_STORE:
        app.state.startup = environ["P150_BRANCH_REQUIRED"]
        extension = APIRouter()
        extension.add_api_route("/items", store, methods=["POST"], response_model=Item)
        app.include_router(extension)
    return app

app = create_app()
"""

PG_APP = """\
from contextlib import asynccontextmanager
from fastapi import FastAPI
from pyrustc_pg import acquire, close_pool, fetch_text, open_pool

@asynccontextmanager
async def lifespan(app: FastAPI):
    await open_pool("P150_POSTGRES", 1, 2.0)
    try:
        yield
    finally:
        await close_pool(2.0)

app = FastAPI(openapi_url=None, lifespan=lifespan)

@app.get("/database")
async def database() -> str:
    await acquire(2.0)
    return await fetch_text("SELECT current_database()::text", 2.0)
"""


def observe(port, method, path, body=b""):
    status, headers, data = tcp_request(port, method, path, body)
    return status, headers.get("content-type"), headers.get("allow"), data


def verify_assembly(cli, work):
    source, project = service_fixture(work / "static-assembly", APP)
    profile = source.with_name("asm_profile.py")
    output, cache = work / "assembly.elf", work / "assembly-cache"
    cases = (
        ("GET", "/first", b"", 200),
        ("POST", "/items", b'{"value":7}', 200),
        ("POST", "/items", b'{"value":0}', 422),
        ("GET", "/items", b"", 405),
    )
    count = 0
    for enabled in (True, False):
        profile.write_text(f"ENABLE_STORE = {enabled}\n")
        invoke(cli, "check", "--project", project)
        cached(cli, project, output, cache, "miss")
        selected = cases if enabled else (
            ("GET", "/first", b"", 200), ("POST", "/items", b'{"value":7}', 404),
        )
        with patch.dict(os.environ):
            os.environ.pop("P150_BRANCH_REQUIRED", None)
            if enabled:
                refuse_startup(output, source.parent, "P150_UNUSED_TEST_SENTINEL")
                os.environ["P150_BRANCH_REQUIRED"] = "tested"
            with cpython_server(source.parent, "main:app") as reference, serve(output) as native:
                for method, path, body, expected in selected:
                    actual = observe(native, method, path, body)
                    assert actual == observe(reference, method, path, body), (method, path, actual)
                    assert actual[0] == expected
                    count += 1

    before = digest(output)
    profile.write_text('from os import getenv\nENABLE_STORE = getenv("P150_ENABLE_STORE")\n')
    checked = invoke(cli, "check", "--project", project, expected=1)
    built = invoke(cli, "build", "--project", project, "-o", output, "--cache-dir", cache, expected=1)
    assert checked.stderr == built.stderr and "main.py:" in built.stderr
    assert "app assembly condition must be a static boolean" in built.stderr
    assert digest(output) == before
    print(f"static assembly TCP {count}/6; selected startup failure preserved; transitive profile invalidates cache; dynamic rejection preserves ELF")
    verify_inactive_factory_bindings(cli, source, project, output, cache, before)


def verify_inactive_factory_bindings(cli, source, project, output, cache, checksum):
    # Keep the endpoint at module scope so the assembly check also exercises Native code generation.
    prefix = """\
from fastapi import FastAPI
ENABLED = True
def root() -> int:
    return 1
def create_app():
    if False:
"""
    suffix = """\
    app = FastAPI(openapi_url=None)
    if ENABLED:
        app.add_api_route("/", root)
    return app
app = create_app()
"""
    for binding in ("ENABLED, other = False, 0", "for ENABLED in ():\n    pass"):
        text = prefix + indent(binding, "        ") + "\n" + suffix
        source.write_text(text, encoding="utf-8")
        reference = subprocess.run(
            [sys.executable, "-B", "-c", "import main"], cwd=source.parent, capture_output=True, timeout=10,
        )
        assert reference.returncode != 0 and b"UnboundLocalError" in reference.stderr
        line = text.splitlines().index("    if ENABLED:") + 1
        refuse_build(cli, project, output, cache, checksum, f"main.py:{line}:8:",
                     "local declaration 'ENABLED' is used before initialization")
    print("inactive factory bindings: CPython 2/2, matching check/build diagnostics and warm-cache ELF preservation")


def verify_db_settings(cli, work, dsn):
    _, project = service_fixture(work / "runtime-postgres", PG_APP)
    with project.open("a", encoding="utf-8") as manifest:
        manifest.write('\npostgresql = "trusted_plaintext"\n')
    output, cache = work / "postgres.elf", work / "postgres-cache"
    build_sentinel = "P150_SYNTHETIC_BUILD_VALUE"
    with patch.dict(os.environ, {"P150_POSTGRES": build_sentinel}):
        built = invoke(cli, "build", "--project", project, "-o", output, "--cache-dir", cache)
    assert "build cache miss" in built.stdout.splitlines()
    assert build_sentinel not in built.stdout + built.stderr
    before = digest(output)
    for path in (output, *(entry for entry in cache.rglob("*") if entry.is_file())):
        assert build_sentinel.encode() not in path.read_bytes()

    for name in ("postgres", "template1"):
        runtime_dsn = urlunsplit(urlsplit(dsn)._replace(path=f"/{name}"))
        with patch.dict(os.environ, {"P150_POSTGRES": runtime_dsn}):
            cached(cli, project, output, cache, "hit")
            assert digest(output) == before
            for path in (output, *(entry for entry in cache.rglob("*") if entry.is_file())):
                assert runtime_dsn.encode() not in path.read_bytes()
            with serve(output) as port:
                status, media_type, _, body = observe(port, "GET", "/database")
                assert (status, media_type, json.loads(body)) == (200, "application/json", name)
    print("runtime PostgreSQL settings TCP 2/2 on one ELF; cache hits; fixture values absent from ELF and cache")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--postgres", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="v150-static-assembly-") as directory:
        work = Path(directory)
        if args.postgres:
            verify_db_settings(args.cli.resolve(), work, os.environ["P140_POSTGRES_REFERENCE"])
        else:
            verify_assembly(args.cli.resolve(), work)


if __name__ == "__main__":
    main()
