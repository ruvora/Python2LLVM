"""Exercise the paired release-shaped bundles in a disconnected Linux build host."""
import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import build, request, serve
from check_v120_adoption import (
    HELLO_REV, PGSTAC_REV, WEBUI_REV, audit_blocker, cached, check_calculator,
    check_hello, digest, export, install, invoke, responses,
)
from check_v130_compatibility import CASES, FIXTURE


ROOT = Path(__file__).resolve().parents[3]
NATIVE = "v1.3.0-a4-preview"
HYBRID = NATIVE + "-hybrid"


def manifest(bundle):
    return json.loads((bundle / "payload/release.json").read_text(encoding="utf-8"))["files"]


def compare_payloads(native, hybrid, approved):
    native_files = manifest(native)
    hybrid_files = manifest(hybrid)
    expected = {name: checksum for name, checksum in manifest(approved).items()
                if name.startswith("hybrid/")}
    actual = {name: checksum for name, checksum in hybrid_files.items()
              if name.startswith("hybrid/")}
    assert expected == actual and "hybrid/bin/pyrustc" in actual
    assert native_files == {name: checksum for name, checksum in hybrid_files.items()
                            if name not in actual}
    return {name: checksum for name, checksum in native_files.items()
            if name == "service/composed.a" or name.startswith("service/generalized")}


def check_host_cache(cli, project, cache, output, approved_host, service_host):
    installed_host = cli.resolve().parent / service_host
    original = digest(installed_host)
    assert original != digest(approved_host)
    cached(cli, project, output, cache, "miss")
    candidate_elf = digest(output)
    cached(cli, project, output, cache, "hit")
    assert digest(output) == candidate_elf

    # Hold the version, installed path, project and cache key fixed. Replace
    # only the archive in this disposable prefix, then put its bytes back.
    with tempfile.TemporaryDirectory(dir=installed_host.parent) as temp:
        original_host = Path(temp) / "original.a"
        installed_host.rename(original_host)
        try:
            shutil.copyfile(approved_host, installed_host)
            cached(cli, project, output, cache, "miss")
            assert digest(output) != candidate_elf
            cached(cli, project, output, cache, "hit")
            refused = invoke(output, "--listen", "0.0.0.0:0", expected=2)
            assert "usage:" in refused.stderr
        finally:
            original_host.replace(installed_host)
    assert digest(installed_host) == original
    cached(cli, project, output, cache, "miss")
    assert digest(output) == candidate_elf
    cached(cli, project, output, cache, "hit")
    print(f"cache: replacing only {service_host} invalidates the cached ELF")


def integration(cli, work, target):
    app = work / "combined"
    shutil.copytree(FIXTURE, app)
    project = app / "pyrustc.toml"
    project.write_text(project.read_text().replace("adoption.main:app", "adoption.deployment:app"),
                       encoding="utf-8")
    build(cli, project, target)
    paths = ["/lifetime/started", "/lifetime/request", "/lifetime/function", "/combined?value=2",
             "/lifetime/request", "/lifetime/function", "/combined?value=bad",
             "/lifetime/request", "/lifetime/function"]
    cases = CASES + [{"id": str(i), "method": "GET", "path": path} for i, path in enumerate(paths)]
    with patch.dict(os.environ, {"PYTHONPATH": str(app / "vendor")}):
        with cpython_server(app, "adoption.deployment:app") as port:
            expected = responses(port, cases)
    values = expected[len(CASES):]
    assert [json.loads(case["body"]) for case in values if case["status"] == 200] == [
        1, 0, 0, 19, 1, 1, 2, 2,
    ], values
    assert values[6]["status"] == 422
    with serve(target) as port:
        assert responses(port, cases) == expected
    print(f"combined adoption: {len(cases)} TCP matches including staged cleanup and validation")
    return len(cases)


def build_hybrid_example(cli, work, target):
    project = work / "hybrid-hello"
    shutil.copytree(ROOT / "examples/hello", project)
    manifest_path = project / "pyrustc.toml"
    data = manifest_path.read_text().replace('profile = "native"', 'profile = "hybrid"')
    assert 'profile = "hybrid"' in data
    manifest_path.write_text(data, encoding="utf-8")
    invoke(cli, "check", "--project", manifest_path)
    invoke(cli, "build", "--project", manifest_path, "-o", target)
    assert invoke(target).stdout.strip() == "42"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hello", "calculator", "pgstac", "open-webui", "candidate", "approved", "out"):
        parser.add_argument(f"--{name}", required=True, type=Path)
    parser.add_argument("--blocker-evidence", type=Path)
    args = parser.parse_args()
    pgstac_diagnostic = (
        "P180-S02 stac_fastapi/pgstac/app.py:9:57: unsupported framework or typing symbol typing.cast"
    )
    if args.blocker_evidence is not None:
        evidence = json.loads(args.blocker_evidence.read_text(encoding="utf-8"))["pgstac"]
        assert evidence["revision"] == PGSTAC_REV
        pgstac_diagnostic = evidence["diagnostic"]
    assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
    assert sys.version_info[:3] == (3, 14, 8)
    assert [version(name) for name in ("fastapi", "pydantic", "uvicorn")] == [
        "0.167.0", "2.14.4", "0.56.0",
    ]
    out = args.out.resolve()
    out.mkdir()
    native = args.candidate / "native"
    hybrid = args.candidate / "hybrid"
    hosts = compare_payloads(native, hybrid, args.approved / "hybrid")

    with tempfile.TemporaryDirectory(prefix="v130-adoption-") as temp:
        work = Path(temp)
        hello = work / "hello-fastapi"
        export(args.hello.resolve(), HELLO_REV, hello)
        acceptance, cli = check_hello(
            hello, work, out, native, args.approved / "native", NATIVE,
            approved_version="v1.2.0", names=("hello-v12", "hello-v13"),
        )
        calculator = check_calculator(cli, args.calculator.resolve(), work,
                                      output=out / "calculator.elf")
        combined = integration(cli, work, out / "combined.elf")
        blockers = {
            "pgstac": audit_blocker(
                cli, args.pgstac.resolve(), work, "pgstac", PGSTAC_REV,
                "stac_fastapi.pgstac.app:create_app",
                pgstac_diagnostic,
            ),
            "open-webui": audit_blocker(
                cli, args.open_webui.resolve(), work, "open-webui", WEBUI_REV,
                "open_webui.main:app",
                "P180-S02 open_webui/__init__.py:3:8: unsupported or unresolved import 'random'",
                subtree="backend",
            ),
        }

        hybrid_prefix = work / "hybrid-prefix"
        install(hybrid, hybrid_prefix, HYBRID)
        hybrid_cli = hybrid_prefix / "bin/pyrustc"
        install(args.approved / "hybrid", hybrid_prefix, "v1.2.0-hybrid")
        install(hybrid, hybrid_prefix, HYBRID, rollback=True)
        build_hybrid_example(hybrid_cli, work, out / "hybrid-hello.elf")
        build(cli, ROOT / "examples/inventory-service/pyrustc.toml", out / "a7b.elf", host="generalized-http.a")
        for name, project in (
            ("a7b", ROOT / "examples/inventory-service/pyrustc.toml"),
            ("legacy-order", ROOT / "examples/order-service/pyrustc.toml"),
        ):
            build(hybrid_cli, project, out / f"{name}-hybrid.elf", audit_generalized=name == "a7b")
            if name == "legacy-order":
                build(cli, project, out / f"{name}.elf", audit_generalized=False)
            assert digest(out / f"{name}.elf") == digest(out / f"{name}-hybrid.elf")

        http_host = "service/generalized-http.a"
        if http_host not in hosts:
            http_host = "service/generalized.a"
        for name, source, library, previous in (
            ("generalized", hello / "pyrustc.toml", http_host, "service/generalized.a"),
            ("legacy", ROOT / "examples/order-service/pyrustc.toml", "service/composed.a", "service/composed.a"),
        ):
            check_host_cache(cli, source, work / f"{name}-host-cache", work / f"{name}-cached.elf",
                             args.approved / "native/payload" / previous, library)
        # Restore into an empty prefix and cold-build one app without the cache.
        restore = work / "restored"
        install(native, restore, NATIVE)
        cold = work / "restored-hello.elf"
        invoke(restore / "bin/pyrustc", "build", "--project", hello / "pyrustc.toml", "-o", cold)
        assert digest(cold) == digest(out / "hello-v13.elf")
    print("paired installers: unchanged Hybrid files, identical service ELFs and cold offline restore")
    (out / "adoption.json").write_text(json.dumps({
        "baseline": "v1.2.0", "preview": NATIVE, "hosts": hosts,
        "hello": acceptance, "calculator": calculator, "combined_tcp_cases": combined,
        "blockers": blockers, "offline_restore": True, "hybrid_identical": True,
        "host_only_cache_invalidation": ["legacy", "generalized"],
        "deployment": {path.name: digest(path) for path in sorted(out.glob("*.elf"))},
    }, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
