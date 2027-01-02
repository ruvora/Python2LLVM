"""Validate the pinned, unchanged CWeather backend from release-shaped installations."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Event
from unittest.mock import patch

from check_service_ir import lower
from check_service_product import build, serve
from check_service_safety import build as build_sanitized
from check_v120_adoption import export
from check_v150_cweather import CASES, ORIGIN, UPSTREAM_TOKEN, digest, observe, provider
from cli import load_project
from service import ServiceUnsupported, plan_general_service

ROOT = Path(__file__).resolve().parents[3]
FROZEN = ROOT / "docs/benchmarks/evidence/v1.5.0/a1/cweather-tcp.json"
REVISION = "ae96a0d588a1eaa9309f72fe320dc6da8d89c8d9"
PROJECT = """
schema_version = 1
[project]
name = "cweather"
kind = "service"
entry = "main:app"
[build]
profile = "native"
target = "x86_64-unknown-linux-gnu"
[service]
concurrency = "preserve"
dotenv = "disabled"
"""


def collect(launch, work, expected):
    assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
    with provider(work) as (address, ca, received):
        with patch.dict(os.environ, {
            "BASE_URL": address, "API_KEY": UPSTREAM_TOKEN, "FRONTEND_URL": ORIGIN,
            "SSL_CERT_FILE": str(ca), "PYTHON_DOTENV_DISABLED": "1",
            "no_proxy": "127.0.0.1", "NO_PROXY": "127.0.0.1",
        }):
            with launch() as port:
                actual = [observe(port, *case) for case in CASES]
            for index, overrides in ((6, {"API_KEY": ""}), (7, {"SSL_CERT_FILE": ""})):
                case = expected["cases"][index]
                with patch.dict(os.environ, overrides), launch() as port:
                    actual.append(observe(port, case["case"], case["method"], case["target"], case["request_headers"]))
            assert actual == expected["cases"], (actual, expected["cases"])
            for key in ("API_KEY", "BASE_URL"):
                with patch.dict(os.environ):
                    del os.environ[key]
                    with launch() as port:
                        assert observe(port, *CASES[0]) == expected["cases"][0]
                        assert observe(port, "missing-settings", "GET", "/weather?city=Seoul", {}) == expected["cases"][6]
            assert received == expected["provider_requests"], received
    return actual, received


def install(bundle, prefix):
    subprocess.run([bundle / "install.sh", "--prefix", prefix], check=True)
    return prefix / "bin/pyrustc"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider-directory", type=Path)
    parser.add_argument("--inspect", action="store_true")
    for name in ("source", "candidate", "compiler", "out"):
        parser.add_argument(f"--{name}", type=Path)
    args = parser.parse_args()
    if args.provider_directory:
        # The standalone Debian test joins this provider's loopback-only
        # network namespace. Its filesystem and executable are separate.
        with provider(args.provider_directory) as (address, _, _):
            temporary = args.provider_directory / "provider.tmp"
            temporary.write_text(address + "\n", encoding="ascii")
            temporary.rename(args.provider_directory / "provider.url")
            Event().wait()
        return
    if not args.source or not args.compiler or (not args.inspect and not (args.candidate and args.out)):
        parser.error("--source and --compiler are required, plus --candidate and --out for deployment")

    expected = json.loads(FROZEN.read_text(encoding="utf-8"))
    with tempfile.TemporaryDirectory(prefix="v150-cweather-adoption-") as directory:
        work = Path(directory)
        source = work / "backend"
        export(args.source.resolve(), REVISION, source, subtree="backend")
        original = {path.relative_to(source): digest(path) for path in source.rglob("*") if path.is_file()}
        assert {name: original[Path(name)] for name in expected["source"]} == expected["source"]
        project = source / "pyrustc.toml"
        project.write_text(PROJECT.lstrip(), encoding="utf-8")
        if args.inspect:
            config = load_project(project)
            assert config.dotenv_disabled
            try:
                plan_general_service(source, "main", "app", "preserve")
            except ServiceUnsupported as error:
                assert "unsupported or unresolved import 'dotenv'" in str(error)
            else:
                raise AssertionError("dotenv needs the explicit disabled profile")
            plan = json.loads(plan_general_service(source, "main", "app", "preserve",
                                                   dotenv_disabled=config.dotenv_disabled).wire)
            assert plan["requires_disabled_dotenv"]
            assert {route["path"] for route in plan["routes"]} == {"/", "/weather"}
            assert len(lower(args.compiler, plan)["control_flow"]["routes"]) == 2
            print("Original CWeather compile plan and VerifiedMir routes 2/2 PASS")
            return

        assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
        out = args.out.resolve()
        out.mkdir()
        # Place a canary in the parent to check the disabled deployment profile.
        (work / ".env").write_text("API_KEY=must-not-be-loaded\n", encoding="utf-8")

        binaries = {}
        for profile, bundle in (("native", "native"), ("hybrid", "hybrid"), ("restored", "native")):
            cli = install(args.candidate.resolve() / bundle, work / profile)
            binary = out / f"cweather-{profile}.elf"
            build(cli, project, binary, host="generalized-http-client.a")
            binaries[profile] = digest(binary)
        assert len(set(binaries.values())) == 1, binaries
        binary = out / "cweather-native.elf"
        assert UPSTREAM_TOKEN.encode() not in binary.read_bytes()
        assert b"must-not-be-loaded" not in binary.read_bytes()
        cases, requests = collect(lambda: serve(binary), work, expected)

        with patch.dict(os.environ):
            os.environ.pop("PYTHON_DOTENV_DISABLED", None)
            rejected = subprocess.run([binary], cwd=source, capture_output=True, timeout=5, check=False)
        assert rejected.returncode == 3 and b"requires PYTHON_DOTENV_DISABLED=1" in rejected.stderr
        assert b"listening" not in rejected.stderr
        instrumented = work / "cweather-sanitized.elf"
        build_sanitized(args.compiler, args.candidate / "native/payload/service/generalized-http-client.a",
                        source, "main", "app", "preserve", instrumented, dotenv_disabled=True)
        collect(lambda: serve(instrumented, forbidden_diagnostic="Sanitizer"), work, expected)
        final = {path.relative_to(source): digest(path) for path in source.rglob("*") if path.is_file() and path != project}
        assert final == original
    result = {
        "revision": REVISION, "source": expected["source"], "original_files_preserved": len(original),
        "tcp_cases": cases, "provider_requests": requests, "missing_optional_settings": 2,
        "enabled_dotenv_rejected": True, "offline_elf_sha256": binaries, "sanitizer": True,
    }
    (out / "adoption.json").write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"CWeather Native TCP {len(cases)}/8, HTTPS provider {len(requests)}/2, offline ELF {len(binaries)}/3 PASS")


if __name__ == "__main__":
    main()
