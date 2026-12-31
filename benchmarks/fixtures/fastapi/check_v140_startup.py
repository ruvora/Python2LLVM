"""Compare Native startup settings with pinned CPython and exercise the object cache."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import serve, service_fixture, tcp_request
from check_v120_adoption import cached, digest, invoke


CONFIG = """\
from os import environ as settings, getenv as read
from pathlib import Path, PurePosixPath as Pure

ROUTES = Pure("/api").joinpath("settings")
VERSION = str(ROUTES / "version.txt")
SUFFIX = Path("item.").suffix
TEXT = read("P140_START_TEXT", default="fallback")
MAYBE = read("P140_START_MAYBE")
RATE = int(read("P140_START_RATE", "1_000"))
DEBUG = bool(settings.get("P140_START_DEBUG"))
NEEDED = settings["P140_START_REQUIRED"]
"""

MAIN = """\
from fastapi import APIRouter, FastAPI, Request
from os import getenv
from settings import DEBUG, MAYBE, NEEDED, RATE, SUFFIX, TEXT, VERSION

router = APIRouter()

@router.get(VERSION)
def version() -> str:
    return TEXT

@router.get("/maybe")
def maybe() -> str:
    value = MAYBE
    if value is None:
        return "absent"
    return value

@router.get("/rate")
def rate() -> int:
    return RATE

@router.get("/debug")
def debug() -> bool:
    return DEBUG

@router.get("/required")
def required() -> str:
    return NEEDED

@router.get("/app")
def label(request: Request) -> str:
    return request.app.state.label

@router.get("/suffix")
def suffix() -> str:
    return SUFFIX

def make():
    app = FastAPI(openapi_url=None)
    app.state.label = getenv("P140_START_APP", "factory")
    unused = int(getenv("P140_START_UNUSED", "12"))
    app.include_router(router)
    return app

app = make()
"""

ENV_NAMES = tuple("P140_START_" + name for name in
                  ("TEXT", "MAYBE", "RATE", "DEBUG", "REQUIRED", "APP", "UNUSED", "DEFAULT"))
PATHS = ("/api/settings/version.txt", "/maybe", "/rate", "/debug", "/required", "/app", "/suffix")


def response(port, path):
    status, headers, wire = tcp_request(port, "GET", path, b"")
    return status, headers.get("content-type"), wire


def refuse_startup(binary, source, value):
    reference = subprocess.run([sys.executable, "-B", "-c", "import main"], cwd=source,
                               capture_output=True, timeout=10)
    native = subprocess.run([binary, "--listen", "127.0.0.1:0"], capture_output=True, timeout=10)
    assert reference.returncode != 0
    assert native.returncode != 0 and b"state initialization failed" in native.stderr
    assert b"service listening" not in native.stderr
    assert value.encode() not in native.stderr + native.stdout, "startup error exposed an environment value"


def refuse_build(cli, project, output, cache, checksum, location, diagnostic):
    checked = invoke(cli, "check", "--project", project, expected=1)
    built = invoke(cli, "build", "--project", project, "-o", output, "--cache-dir", cache, expected=1)
    assert checked.stderr == built.stderr
    assert location in checked.stderr and diagnostic in checked.stderr, checked.stderr
    assert digest(output) == checksum


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    args = parser.parse_args()
    cli = args.cli.absolute()
    with tempfile.TemporaryDirectory(prefix="v140-startup-") as temp, patch.dict(os.environ):
        root = Path(temp)
        for name in ENV_NAMES:
            os.environ.pop(name, None)
        source, project = service_fixture(root / "startup", MAIN)
        transitive = source.with_name("settings.py")
        transitive.write_text(CONFIG, encoding="utf-8")
        output = root / "startup.elf"
        cache = root / "cache"
        invoke(cli, "check", "--project", project)
        sentinel = "UNIQUE_BUILD_ENV_VALUE_124767"
        with patch.dict(os.environ, dict.fromkeys(ENV_NAMES, sentinel)):
            cached(cli, project, output, cache, "miss")
        original = digest(output)
        assert sentinel.encode() not in output.read_bytes(), "build environment embedded in ELF"
        for slot in cache.iterdir():
            with slot.open("rb") as stream:
                assert sentinel.encode() not in stream.readline(), "build environment stored in cache metadata"

        for settings in (
            {"P140_START_REQUIRED": "required"},
            {"P140_START_REQUIRED": "different", "P140_START_TEXT": "별빛 🌟", "P140_START_MAYBE": "",
             "P140_START_RATE": " \t-9_223_372_036_854_775_808 ", "P140_START_DEBUG": "0", "P140_START_APP": "instance"},
        ):
            with patch.dict(os.environ, settings):
                cached(cli, project, output, cache, "hit")
                assert digest(output) == original
                with cpython_server(source.parent, "main:app") as port:
                    expected = [response(port, path) for path in PATHS]
                with serve(output) as port:
                    assert [response(port, path) for path in PATHS] == expected
        refuse_startup(output, source.parent, sentinel)
        with patch.dict(os.environ, {"P140_START_REQUIRED": "required", "P140_START_UNUSED": sentinel}):
            refuse_startup(output, source.parent, sentinel)

        transitive.write_text(CONFIG.replace('joinpath("settings")', 'joinpath("v2")'), encoding="utf-8")
        cached(cli, project, output, cache, "miss")
        updated = digest(output)
        assert updated != original
        cached(cli, project, output, cache, "hit")
        with patch.dict(os.environ, {"P140_START_REQUIRED": "required"}):
            with serve(output) as port:
                assert response(port, PATHS[0])[0] == 404
                assert response(port, "/api/v2/version.txt")[2] == b'"fallback"'

        for statement, diagnostic in (
            ('BROKEN = Path("somewhere").read_text()', "unsupported pure path operation 'read_text'"),
            ('settings["P140_START_TEXT"] = "value"', "unsupported dynamic assignment or registration"),
        ):
            transitive.write_text(CONFIG + "\n" + statement + "\n", encoding="utf-8")
            refuse_build(cli, project, output, cache, updated,
                         f"settings.py:{len(CONFIG.splitlines()) + 2}:", diagnostic)

        transitive.write_text(CONFIG.replace('joinpath("settings")', 'joinpath("v2")'), encoding="utf-8")
        function_default = (
            "from os import environ\n"
            "def unused(value: str = environ['P140_START_DEFAULT']):\n"
            "    pass\n"
        )
        original_initializer = 'unused = int(getenv("P140_START_UNUSED", "12"))'
        alias_conversion = MAIN.replace(original_initializer, "unused = int(TEXT)")
        assert alias_conversion != MAIN
        for app, expression, exception, diagnostic in (
            (function_default + MAIN, "environ['P140_START_DEFAULT']", b"KeyError",
             "startup environment reads require a module or factory state initializer"),
            (alias_conversion, "int(TEXT)", b"ValueError",
             "startup environment conversions require a direct environment read"),
        ):
            source.write_text(app, encoding="utf-8")
            with patch.dict(os.environ, {"P140_START_REQUIRED": "required"}):
                reference = subprocess.run([sys.executable, "-B", "-c", "import main"],
                                           cwd=source.parent, capture_output=True, timeout=10)
            assert reference.returncode != 0 and exception in reference.stderr, exception
            line, column = next((number, row.index(expression) + 1)
                                for number, row in enumerate(app.splitlines(), 1) if expression in row)
            refuse_build(cli, project, output, cache, updated, f"main.py:{line}:{column}:", diagnostic)

    print("v1.4 startup configuration: 14 TCP matches, startup failures, build cache and ELF preservation")
    print("startup effect regressions: function default and unused alias conversion rejected at source")



if __name__ == "__main__":
    main()
