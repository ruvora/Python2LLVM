"""Verify v1.3.0 static compatibility in the installed Native service path."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import build, serve
from check_v120_adoption import cached, digest, invoke, responses


FIXTURE = Path(__file__).with_name("v130-static")
ENTRY = "adoption.main:app"
CASES = [
    {"id": f"base64-{case}", "method": "GET", "path": f"/compat/encoding/{case}"}
    for case in range(6)
] + [
    {"id": "locked-helpers", "method": "GET", "path": "/compat/score?value=2"},
    {"id": "invalid", "method": "GET", "path": "/compat/score?value=no"},
]


def verify_tcp(executable, app):
    with patch.dict(os.environ, {"PYTHONPATH": str(app / "vendor")}):
        with cpython_server(app, ENTRY) as port:
            expected = responses(port, CASES)
    assert [item["body"] for item in expected[:6]] == ["true"] * 6
    assert expected[6]["body"] == "12"
    assert expected[7]["status"] == 422
    with serve(executable) as port:
        assert responses(port, CASES) == expected


def allocations(cli, engine, project):
    plan = json.loads(invoke(cli, "inspect", "--project", project, "--emit=service-plan").stdout)
    index = next(index for index, route in enumerate(plan["routes"])
                 if route["path"] == "/compat/encoding/{case}")
    cases = [{"path": {"case": str(case)}, "query": [], "headers": [], "body": []}
             for case in range(6)]
    result = subprocess.run(
        [engine, "service-probe", str(index), "--sweep-allocations"],
        input=json.dumps(plan) + "\n" + json.dumps(cases), text=True,
        capture_output=True, check=True, timeout=60,
    )
    reports = json.loads(result.stdout)
    assert len(reports) == len(cases)
    assert reports[0]["allocations"] == 0 and reports[4]["allocations"] >= 2, reports
    faults = 0
    for item in reports:
        assert item["status"] == 0 and item["value"] is True and item["calls"] == 1, item
        injected = item["injected"]
        assert len(injected) == item["allocations"], item
        assert all(failed["status"] == 8 and failed["calls"] == 1 for failed in injected), item
        faults += len(injected)
    return faults


def expect_refusal(cli, project, binary, cache, exit_code, text):
    original = digest(binary)
    check = invoke(cli, "check", "--project", project, expected=exit_code)
    build = invoke(cli, "build", "--project", project, "-o", binary, "--cache-dir", cache,
                   expected=exit_code)
    assert text in check.stderr and check.stderr == build.stderr, (check.stderr, build.stderr)
    assert digest(binary) == original


def update_source(path, lock, text):
    before = digest(path)
    path.write_text(text, encoding="utf-8")
    lock.write_text(lock.read_text(encoding="utf-8").replace(before, digest(path)), encoding="utf-8")


def verify_locks(cli, project, binary, cache):
    app = project.parent
    lock = app / "dependencies.lock.toml"
    formatter = app / "vendor/codecpack/formatter.py"
    weight = app / "vendor/weightcore.py"
    original_weight = weight.read_text(encoding="utf-8")

    weight.write_text(original_weight.replace("+ 3", "+ 4"), encoding="utf-8")
    expect_refusal(cli, project, binary, cache, 2, "content does not match the lockfile")
    weight.write_text(original_weight, encoding="utf-8")
    update_source(weight, lock, original_weight.replace("+ 3", "+ 4"))
    cached(cli, project, binary, cache, "miss")
    with serve(binary) as port:
        assert responses(port, CASES)[6]["body"] == "13"
    cached(cli, project, binary, cache, "hit")

    update_source(formatter, lock, formatter.read_text(encoding="utf-8").replace('len(encode(b"ABC"))', 'len(encode(b"ABCD"))'))
    cached(cli, project, binary, cache, "miss")
    with serve(binary) as port:
        assert responses(port, CASES)[6]["body"] == "17"
    cached(cli, project, binary, cache, "hit")

    valid = lock.read_text(encoding="utf-8")
    lock.write_text(valid.replace('requires = ["weightcore"]', 'requires = []'), encoding="utf-8")
    expect_refusal(cli, project, binary, cache, 1, "vendor/codecpack/formatter.py:3:")
    lock.write_text(valid, encoding="utf-8")
    collision = app / "codecpack.py"
    collision.write_text("", encoding="utf-8")
    expect_refusal(cli, project, binary, cache, 1, "locked import root 'codecpack' conflicts")
    collision.unlink()

    extension = weight.with_suffix(".so")
    extension.write_bytes(b"")
    expect_refusal(cli, project, binary, cache, 1, "unsupported extension for locked module 'weightcore'")
    extension.unlink()

    formatter_source = formatter.read_text(encoding="utf-8")
    update_source(formatter, lock, formatter_source.replace('encode(b"x")', 'encode(b"x", b"-_")'))
    expect_refusal(cli, project, binary, cache, 1, "base64.b64encode requires one positional bytes argument")
    update_source(formatter, lock, formatter_source.replace('encode(b"x")', 'encode("x")'))
    expect_refusal(cli, project, binary, cache, 1, "Native base64.b64encode requires bytes")
    update_source(formatter, lock, formatter_source.replace("from weightcore import", "from weightcore.missing import"))
    expect_refusal(cli, project, binary, cache, 1, "Native module 'weightcore.missing' is missing")
    update_source(formatter, lock, 'raise RuntimeError("imported")\n' + formatter_source)
    expect_refusal(cli, project, binary, cache, 1, "unsupported dynamic declaration or registration")


def verify_import_collisions(cli, work):
    app = work / "collisions"
    shutil.copytree(FIXTURE, app)
    project = app / "pyrustc.toml"
    binary = work / "collisions.elf"
    cache = work / "collisions-cache"
    vendor = app / "vendor"
    secondary = app / "secondary"
    secondary.mkdir()
    (vendor / "weightcore.py").rename(secondary / "weightcore.py")
    lock = app / "dependencies.lock.toml"
    source = lock.read_text(encoding="utf-8")
    section = 'name = "weightcore"\nversion = "1.0.0"\nroot = "vendor"'
    assert source.count(section) == 1
    lock.write_text(source.replace(section, section.replace('root = "vendor"', 'root = "secondary"'))
                    .replace('path = "vendor/weightcore.py"', 'path = "secondary/weightcore.py"'),
                    encoding="utf-8")

    cached(cli, project, binary, cache, "miss")
    cached(cli, project, binary, cache, "hit")
    with serve(binary) as port:
        assert responses(port, CASES)[6]["body"] == "12"

    cases = (
        ("weightcore", "def adjust(value: int) -> int:\n    return value + 100\n",
         "import weightcore; print(weightcore.adjust(1))", "101", "vendor/codecpack/formatter.py:3:1"),
        ("base64", "def b64encode(value: bytes) -> bytes:\n    return b'local'\n",
         "import base64; print(base64.b64encode(b'x'))", "b'local'", "vendor/codecpack/formatter.py:1:8"),
        ("fastapi", "MARKER = 'local'\n",
         "import fastapi; print(fastapi.MARKER)", "local", "adoption/main.py:1:1"),
    )
    for name, source, command, result, location in cases:
        shadow = vendor / f"{name}.py"
        shadow.write_text(source, encoding="utf-8")
        with patch.dict(os.environ, {"PYTHONPATH": os.pathsep.join(map(str, (vendor, secondary)))}):
            assert subprocess.check_output(
                [sys.executable, "-B", "-c", command], cwd=app, text=True, timeout=15,
            ).strip() == result
        expect_refusal(cli, project, binary, cache, 1,
                       f"{location}: import root {name!r} conflicts with dependency source 'vendor/{name}.py'")
        shadow.unlink()
        cached(cli, project, binary, cache, "hit")
    print(f"Lock root collisions: {len(cases)}/{len(cases)} CPython shadows refused with a warm cache and the prior ELF retained")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--engine", type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="v130-static-") as temporary:
        work = Path(temporary)
        app = work / "app"
        shutil.copytree(FIXTURE, app)
        project = app / "pyrustc.toml"
        binary = work / "compat.elf"
        cache = work / "cache"
        cli = args.cli.absolute()
        build(cli, project, binary)
        verify_tcp(binary, app)
        faults = allocations(cli, args.engine.absolute(), project)
        cached(cli, project, binary, cache, "miss")
        cached(cli, project, binary, cache, "hit")
        verify_locks(cli, project, binary, cache)
        verify_import_collisions(cli, work)
    print(f"Static compatibility: {len(CASES)}/{len(CASES)} TCP, {faults}/{faults} clean allocation failures, locked cache and diagnostics")


if __name__ == "__main__":
    main()
