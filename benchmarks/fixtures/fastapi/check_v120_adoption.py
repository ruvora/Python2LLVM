"""Verify the v1.2.0 Native preview from an offline build host."""

import argparse
from hashlib import file_digest
from importlib.metadata import version
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from check_service_integration import cpython_server
from check_service_product import build, request, serve

FIXTURES = Path(__file__).resolve().parent
ACCEPTANCE = FIXTURES / "v120-a0"
sys.path.insert(0, str(ACCEPTANCE))
from capture_tcp import request as acceptance_request

HELLO_REV = "3bc81b282005586de0ecc013249884098064e896"
PGSTAC_REV = "569df22c01ccc7e72d80bac5b63d8fad0f636e40"
WEBUI_REV = "b8112d72b95e480f946f0688bed29321b61e65af"
APPROVED_VERSION = "v1.1.0"
PREVIEW_VERSION = "v1.2.0-a4-preview"
CALCULATOR_REV = "75eabc9fb0bd2fa6d851c43dd690411072346854"


def invoke(*command, expected=0):
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    assert result.returncode == expected, result
    return result


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def export(source, revision, target, subtree=None):
    git = ("git", "-c", f"safe.directory={source}", "-C", source)
    assert invoke(*git, "rev-parse", "HEAD").stdout.strip() == revision
    tree = f"{revision}:{subtree}" if subtree else revision
    target.mkdir()
    with tempfile.TemporaryFile() as archive:
        subprocess.run([*git, "archive", "--format=tar", tree], stdout=archive, check=True)
        archive.seek(0)
        with tarfile.open(fileobj=archive) as files:
            files.extractall(target, filter="data")


def install(bundle, prefix, release, *, rollback=False):
    option = ("--rollback", release) if rollback else ()
    result = invoke(bundle / "install.sh", "--prefix", prefix, *option)
    assert result.stdout.strip() == f"pyrustc {release} active", result
    cli = prefix / "bin/pyrustc"
    assert invoke(cli, "--version").stdout.split()[:2] == ["pyrustc", release]
    assert cli.resolve().parent.name == release


def cached(cli, project, output, directory, status):
    result = invoke(cli, "build", "--project", project, "-o", output, "--cache-dir", directory)
    assert f"build cache {status}" in result.stdout.splitlines(), result


def responses(port, cases):
    return [acceptance_request(case, port) for case in cases]


def check_hello(hello, work, out, candidate, approved, preview=PREVIEW_VERSION, *,
                approved_version=APPROVED_VERSION, names=("hello-v11", "hello-v12")):
    assert invoke("git", "-C", hello, "hash-object", "--no-filters", "main.py").stdout.strip() == (
        "a4903ebd101941c5fc7c4c414946dde608088758"
    )
    originals = {file: digest(file) for file in hello.rglob("*") if file.is_file()}
    project = hello / "pyrustc.toml"
    shutil.copyfile(ACCEPTANCE / "pyrustc.toml", project)
    cases = json.loads((ACCEPTANCE / "requests.json").read_text(encoding="utf-8"))
    expected = json.loads((ACCEPTANCE / "expected.json").read_text(encoding="utf-8"))
    assert len(cases) == len(expected) == 9
    with cpython_server(hello, "main:app") as port:
        assert responses(port, cases) == expected

    prefix = work / "prefix"
    cli = prefix / "bin/pyrustc"
    cache = work / "hello-cache"
    old = out / f"{names[0]}.elf"
    current = out / f"{names[1]}.elf"
    install(approved, prefix, approved_version)
    invoke(cli, "check", "--project", project)
    cached(cli, project, old, cache, "miss")
    approved_digest = digest(old)

    install(candidate, prefix, preview)
    # Exercise the ordinary public build as well as the traced cache path.
    build(cli, project, current)
    preview_digest = digest(current)
    cached(cli, project, current, cache, "miss")
    assert digest(current) == preview_digest
    cached(cli, project, current, cache, "hit")
    assert digest(current) == preview_digest
    with serve(current) as port:
        assert responses(port, cases) == expected
    print("a4 hello-fastapi: unchanged upstream, public Native build, locked CPython and Native TCP 9/9")

    cache_probe = check_import_cache(cli, work)
    approved_payload = prefix / "share/pyrustc/versions" / approved_version
    damaged = approved_payload / "service.py"
    original = damaged.read_bytes()
    try:
        damaged.write_bytes(original + b"\n# rollback integrity probe\n")
        refusal = invoke(candidate / "install.sh", "--prefix", prefix, "--rollback", approved_version, expected=3)
        assert "payload integrity check failed for service.py" in refusal.stderr, refusal
        assert cli.resolve().parent.name == preview
    finally:
        damaged.write_bytes(original)
    install(candidate, prefix, approved_version, rollback=True)
    cached(cli, project, old, cache, "hit")
    assert digest(old) == approved_digest
    cold = work / f"{names[0]}-cold.elf"
    invoke(cli, "build", "--project", project, "-o", cold)
    assert digest(cold) == approved_digest
    with serve(cold) as port:
        assert responses(port, cases) == expected
    install(candidate, prefix, preview, rollback=True)
    assert all(digest(file) == hash_value for file, hash_value in originals.items())
    assert set(file for file in hello.rglob("*") if file.is_file()) == {*originals, project}
    print(f"rollback: damaged payload refused, {approved_version} cache and cold build matched, TCP 9/9")
    return {
        "revision": HELLO_REV, "cpython_cases": len(cases), "preview_cases": len(cases),
        "rollback_cases": len(cases), "original_files_verified": len(originals),
        "damaged_rollback_refused": True,
        "uncached_rollback_build": True,
        "approved_elf_sha256": approved_digest, "preview_elf_sha256": preview_digest,
        "cache": cache_probe,
    }, cli


def check_import_cache(cli, work):
    app = work / "cache-app"
    shutil.copytree(FIXTURES / "a8a", app)
    project = app / "pyrustc.toml"
    output = work / "cached-catalog.elf"
    cache = work / "catalog-cache"
    cached(cli, project, output, cache, "miss")
    first = digest(output)
    cached(cli, project, output, cache, "hit")
    assert digest(output) == first

    routes = app / "routes.py"
    original = routes.read_text(encoding="utf-8")
    assert original.count('"/summary"') == 1
    edited = original.replace('"/summary"', '"/totals"')
    routes.write_text(edited, encoding="utf-8")
    cached(cli, project, output, cache, "miss")
    changed = digest(output)
    assert changed != first
    routes.write_text(edited + "\nimport a4_missing_dependency\n", encoding="utf-8")
    failure = invoke(cli, "build", "--project", project, "-o", output, "--cache-dir", cache, expected=1)
    assert "routes.py:" in failure.stderr and "a4_missing_dependency" in failure.stderr, failure
    assert digest(output) == changed
    with serve(output) as port:
        assert request(port, "GET", "/api/v1/cards/totals", 200) == {"size": 0}
        request(port, "GET", "/api/v1/cards/summary", 404)
    print("a4 cache: repeat hit, version and imported-route misses, failed build preserved serving ELF")
    return {
        "repeat_hit": True, "installed_version_miss": True, "imported_source_miss": True,
        "failed_build_preserved_elf": True, "modified_catalog_elf_sha256": changed,
    }


def check_calculator(cli, checkout, work, *, output=None):
    fixture = FIXTURES / "v130-a0"
    app = work / "calculator"
    export(checkout, CALCULATOR_REV, app)
    originals = {file: digest(file) for file in app.rglob("*") if file.is_file()}
    project = app / "pyrustc.toml"
    shutil.copyfile(fixture / "pyrustc.toml", project)
    if output is None:
        output = work / "calculator.elf"
    build(cli, project, output)

    cases = json.loads((fixture / "requests.json").read_text(encoding="utf-8"))
    expected = json.loads((fixture / "expected.json").read_text(encoding="utf-8"))
    assert len(cases) == len(expected) == 13
    with cpython_server(app, "app.main:app") as port:
        assert responses(port, cases) == expected
    with serve(output) as port:
        assert responses(port, cases) == expected
    assert {file for file in app.rglob("*") if file.is_file()} == {*originals, project}
    assert all(digest(file) == value for file, value in originals.items())
    print("calculator: unchanged upstream, public Native build, locked CPython and Native TCP 13/13")
    return {"revision": CALCULATOR_REV, "cpython_cases": len(cases), "native_cases": len(cases)}


def audit_blocker(cli, checkout, work, name, revision, entry, expected, subtree=None):
    app = work / name
    export(checkout, revision, app, subtree)
    project = app / "pyrustc.toml"
    project.write_text(
        'schema_version = 1\n[project]\n'
        f'name = "{name}"\nkind = "service"\nentry = "{entry}"\n'
        '[build]\nprofile = "native"\ntarget = "x86_64-unknown-linux-gnu"\n', encoding="utf-8",
    )
    output = work / f"{name}.elf"
    checked = invoke(cli, "check", "--project", project, expected=1)
    built = invoke(cli, "build", "--project", project, "-o", output, expected=1)
    diagnostic = checked.stderr.strip()
    assert diagnostic == built.stderr.strip() == expected, (checked, built)
    assert not output.exists()
    print(f"a4 {name}: {diagnostic}")
    return {"revision": revision, "diagnostic": diagnostic, "check_exit": 1, "build_exit": 1}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("acceptance", "pgstac", "open-webui", "candidate", "approved", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--candidate-version", default=PREVIEW_VERSION)
    parser.add_argument("--calculator", type=Path)
    args = parser.parse_args()
    assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
    assert sys.version_info[:3] == (3, 14, 8)
    assert [version(name) for name in ("fastapi", "pydantic", "uvicorn")] == [
        "0.167.0", "2.14.4", "0.56.0",
    ]
    args.out.mkdir()
    with tempfile.TemporaryDirectory(prefix="v120-adoption-") as temporary:
        work = Path(temporary)
        hello = work / "hello-fastapi"
        export(args.acceptance.resolve(), HELLO_REV, hello)
        acceptance, cli = check_hello(
            hello, work, args.out, args.candidate, args.approved, args.candidate_version,
        )
        calculator = check_calculator(cli, args.calculator.resolve(), work) if args.calculator else None
        blockers = {
            "pgstac": audit_blocker(
                cli, args.pgstac.resolve(), work, "pgstac", PGSTAC_REV,
                "stac_fastapi.pgstac.app:create_app",
                "P180-S02 stac_fastapi/pgstac/app.py:9:51: "
                "unsupported framework or typing symbol typing.Type",
            ),
            "open-webui": audit_blocker(
                cli, args.open_webui.resolve(), work, "open-webui", WEBUI_REV,
                "open_webui.main:app",
                "P180-S02 open_webui/__init__.py:2:8: unsupported or unresolved import 'os'",
                subtree="backend",
            ),
        }
    (args.out / "adoption.json").write_text(json.dumps({
        "offline_build": True, "preview": args.candidate_version, "approved": APPROVED_VERSION,
        "acceptance": acceptance, "blockers": blockers,
        **({"calculator": calculator} if calculator is not None else {}),
    }, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
