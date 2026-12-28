"""Resolve and lock the CPython reference environment; never claims native support."""
from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import urllib.error
import urllib.request
import venv
import zipfile

ROOT = Path(__file__).resolve().parents[1]
COMPAT = ROOT / "compat/web"
WORK = ROOT / "target/web-compat"
LOCK = COMPAT / "locks/windows-cpython314"
ENV = WORK / "venv"
PYTHON = ENV / "Scripts/python.exe"
REQUESTED = {"fastapi": "0.167.0", "django": "6.1.4"}


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def normalized(name):
    import re
    return re.sub(r"[-_.]+", "-", name).lower()


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")


def run(args):
    print("Running:", " ".join(map(str, args)), flush=True)
    subprocess.run([str(a) for a in args], check=True, cwd=ROOT)


def registry(name, version):
    url = f"https://pypi.org/pypi/{name}/{version}/json"
    try:
        with urllib.request.urlopen(url, timeout=60) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        raise RuntimeError(f"Requested release unavailable: {name}=={version} ({url}, HTTP {error.code}); no substitute chosen") from error


def acquire_source(package):
    name, version = package["metadata"]["name"], package["metadata"]["version"]
    data = registry(name, version)
    records = []
    directory = WORK / "sources"
    directory.mkdir(parents=True, exist_ok=True)
    for item in data["urls"]:
        if item["packagetype"] != "sdist":
            continue
        path = directory / item["filename"]
        expected = item["digests"]["sha256"]
        if not path.exists() or digest(path) != expected:
            with urllib.request.urlopen(item["url"], timeout=120) as response:
                path.write_bytes(response.read())
        assert digest(path) == expected, path
        records.append(dict(Filename=item["filename"], Url=item["url"], Sha256=expected,
                            Verified=True, LocalPath=path.relative_to(ROOT).as_posix()))
    info = data["info"]
    return normalized(name), dict(RegistryUrl=f"https://pypi.org/pypi/{name}/{version}/json",
        ProjectUrls=info.get("project_urls") or {}, LicenseExpression=info.get("license_expression"),
        License=info.get("license"), LicenseClassifiers=[c for c in info.get("classifiers", []) if c.startswith("License ::")],
        SourceArchives=records, SourceArchiveAvailable=bool(records))


def inventory(report):
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        sources = dict(pool.map(acquire_source, report["install"]))
    packages = []
    for package in report["install"]:
        meta, download = package["metadata"], package["download_info"]
        name, version = normalized(meta["name"]), meta["version"]
        expected = download["archive_info"]["hashes"]["sha256"]
        wheel_name = download["url"].rsplit("/", 1)[1]
        wheel = WORK / "wheelhouse" / wheel_name
        assert wheel.exists() and digest(wheel) == expected, wheel
        license_files = []
        with zipfile.ZipFile(wheel) as archive:
            for filename in archive.namelist():
                basename = Path(filename).name.lower()
                if ".dist-info/" not in filename or not basename.startswith(("license", "copying", "notice", "authors")):
                    continue
                body = archive.read(filename)
                destination = LOCK / "licenses" / f"{name}-{version}" / filename.split(".dist-info/", 1)[1]
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(body)
                license_files.append(dict(Path=destination.relative_to(ROOT).as_posix(),
                                          Sha256=hashlib.sha256(body).hexdigest()))
        packages.append(dict(Name=name, Version=version, RequiresPython=meta.get("requires_python"),
            RequiresDist=meta.get("requires_dist", []), Direct=package.get("requested", False),
            Wheel=dict(Filename=wheel_name, Url=download["url"], Sha256=expected, Verified=True,
                       LocalPath=wheel.relative_to(ROOT).as_posix()), LicenseFiles=license_files, **sources[name]))
    return sorted(packages, key=lambda p: p["Name"])


def feature_inventory():
    provenance_path = LOCK / "provenance.json"
    provenance = json.loads(provenance_path.read_text(encoding="utf-8"))
    versions = {p["Name"]: p["Version"] for p in provenance["Packages"]}
    references = {}
    for framework, path in (("fastapi", WORK / "fastapi-reference.json"), ("django", WORK / "django-reference.json")):
        entry = dict(Status="pending", NativeStatus="pending-not-implemented", Evidence=path.relative_to(ROOT).as_posix())
        if path.exists():
            data = json.loads(path.read_text(encoding="utf-8"))
            if framework == "fastapi":
                assert data["Versions"]["fastapi"] == REQUESTED[framework]
                checks = data["Cases"]
                passed = sum(c["Status"] == "pass" for c in checks)
                failed = sum(c["Status"] == "fail" for c in checks)
                features = [dict(Name=c["Name"], ReferenceStatus=c["Status"], NativeStatus="pending") for c in checks]
                pending = data["Pending"]
            else:
                assert data["framework_target"] == REQUESTED[framework]
                checks = data["checks"]
                passed = sum(c["status"] == "passed" for c in checks)
                failed = sum(c["status"] != "passed" for c in checks)
                features = [dict(Name=c["id"], ReferenceStatus=c["status"], NativeStatus="pending") for c in checks]
                pending = data["not_covered"]
            entry.update(Status="reference-verified" if passed and not failed else "reference-failed", Passed=passed, Failed=failed,
                         EvidenceSha256=digest(path), Features=features, Pending=pending)
        references[framework] = entry
    manifest = [
        '# CPython evidence is a reference oracle, not proof of native framework support.',
        'schema_version = 1', 'status = "reference-ready-native-pending"',
        'native_framework_support = false', 'semantic_reference = "CPython 3.14"',
        'reference_platform = "windows-amd64"', 'requirements = "compat/web/requirements.in"',
        'resolved_lock = "compat/web/locks/windows-cpython314/requirements.txt"',
        'dependency_provenance = "compat/web/locks/windows-cpython314/provenance.json"',
        'compatibility_inventory = "compat/web/compatibility.json"',
        'venv_python = "target/web-compat/venv/Scripts/python.exe"',
        '', '[frameworks.fastapi]', 'requested_version = "0.167.0"', f'resolved_version = "{versions["fastapi"]}"',
        'application = "compat/web/apps/fastapi_reference/app.py"',
        'runner = "scripts/web-fastapi-reference.py"', 'reference_evidence = "target/web-compat/fastapi-reference.json"',
        'native_status = "pending-not-implemented"',
        '', '[frameworks.django]', 'requested_version = "6.1.4"', f'resolved_version = "{versions["django"]}"',
        'application = "compat/web/apps/django_reference"', 'runner = "scripts/web-django-reference.py"',
        'reference_evidence = "target/web-compat/django-reference.json"', 'native_status = "pending-not-implemented"',
        '', '[reproduce]', 'prepare = "py -3.14 scripts/prepare-web-compat.py"',
        'verify = "py -3.14 scripts/prepare-web-compat.py --verify"',
        'fastapi = "target/web-compat/venv/Scripts/python.exe scripts/web-fastapi-reference.py"',
        'refresh_inventory = "py -3.14 scripts/prepare-web-compat.py --inventory"',
        '', '[native_boundaries]', 'cpython_embedding_allowed = false', 'pydantic_core_direct_link_is_sufficient = false',
        'unsupported_dynamic_code_requires_explicit_diagnostic = true',
        'original_framework_routing_required = true',
    ]
    manifest_path = COMPAT / "manifest.toml"
    manifest_path.write_text("\n".join(manifest)+"\n", encoding="utf-8")
    save(COMPAT / "compatibility.json", dict(SchemaVersion=1, Status="reference-ready-native-pending",
        NativeFrameworkSupportDemonstrated=False,
        Definitions=dict(ReferenceVerified="Executed original packages on CPython only", Pending="Not implemented or not verified natively",
                         Unsupported="Requires a separately recorded observed native compiler/runtime limitation; not inferred from installation"),
        ManifestSha256=digest(manifest_path), LockSha256=digest(LOCK / "requirements.txt"),
        DependencyProvenanceSha256=digest(provenance_path), References=references,
        NativeGates=dict(PydanticCoreABI="pending-PoC", ActualFrameworkSourceCompilation="pending",
            DynamicObjectsReflectionAndGC="pending", NativeASGIWSGI="pending", NativeHTTPListener="pending", NativeOnlyDeployment="pending"),
        OptionalCoveragePending=["full upstream suites", "JWT/password cryptographic dependencies in FastAPI", "recursive/union/strict/custom core schema matrix",
                                "production streaming cancellation/backpressure", "PostgreSQL/other databases", "unselected framework extras"],
        Reproduction=dict(Prepare="py -3.14 scripts/prepare-web-compat.py", Refresh="py -3.14 scripts/prepare-web-compat.py --inventory")))
    print("Updated the CPython reference manifest and feature inventory.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resolve", action="store_true", help="Resolve current transitive versions and replace this platform's lock")
    parser.add_argument("--verify", action="store_true", help="Read-only artifact/environment verification")
    parser.add_argument("--inventory", action="store_true", help="Refresh only the manifest/feature status from existing reference evidence")
    args = parser.parse_args()
    if sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 14) or sys.platform != "win32":
        raise SystemExit("Run with Windows CPython 3.14: py -3.14 scripts/prepare-web-compat.py")
    WORK.mkdir(parents=True, exist_ok=True)
    LOCK.mkdir(parents=True, exist_ok=True)
    if args.inventory:
        feature_inventory()
        return
    requirements = LOCK / "requirements.txt"
    provenance_path = LOCK / "provenance.json"
    if args.verify:
        provenance = json.loads(provenance_path.read_text(encoding="utf-8"))
        assert digest(requirements) == provenance["RequirementsSha256"]
        assert digest(COMPAT / "requirements.in") == provenance["RootRequirementsSha256"]
        for package in provenance["Packages"]:
            assert digest(ROOT / package["Wheel"]["LocalPath"]) == package["Wheel"]["Sha256"]
            for record in package["SourceArchives"] + package["LicenseFiles"]:
                assert digest(ROOT / record.get("LocalPath", record.get("Path"))) == record["Sha256"]
        run([PYTHON, "-m", "pip", "check"])
        check = subprocess.check_output([str(PYTHON), "-c", "import importlib.metadata as m,json; print(json.dumps({d.metadata['Name'].lower().replace('_','-'):d.version for d in m.distributions()}))"], text=True)
        installed = json.loads(check)
        for p in provenance["Packages"]:
            assert installed[p["Name"]] == p["Version"], p["Name"]
        inventory_path = COMPAT / "compatibility.json"
        if inventory_path.exists():
            feature_status = json.loads(inventory_path.read_text(encoding="utf-8"))
            assert feature_status["NativeFrameworkSupportDemonstrated"] is False
            assert digest(COMPAT / "manifest.toml") == feature_status["ManifestSha256"]
            assert digest(provenance_path) == feature_status["DependencyProvenanceSha256"]
            for reference in feature_status["References"].values():
                if "EvidenceSha256" in reference:
                    assert digest(ROOT / reference["Evidence"]) == reference["EvidenceSha256"], "Reference evidence changed; refresh --inventory"
        print(f"Verified {len(provenance['Packages'])} CPython reference packages, wheel/source/license hashes and installed versions.")
        return
    for name, version in REQUESTED.items():
        release = registry(name, version)
        assert release["info"]["version"] == version
        assert release["urls"] and any(not f.get("yanked", False) for f in release["urls"])
    if not PYTHON.exists():
        venv.EnvBuilder(with_pip=True).create(ENV)
    if args.resolve or not requirements.exists():
        report_path = WORK / "resolver-report.json"
        run([PYTHON, "-m", "pip", "install", "--dry-run", "--ignore-installed", "--only-binary=:all:",
             "--report", report_path, "-r", COMPAT / "requirements.in"])
        report = json.loads(report_path.read_text(encoding="utf-8"))
        lines = ["# Windows CPython 3.14 resolved wheel lock; generated by scripts/prepare-web-compat.py.",
                 "# Each selected artifact is SHA256 verified. No native framework support is implied."]
        for item in sorted(report["install"], key=lambda i: normalized(i["metadata"]["name"])):
            meta = item["metadata"]
            lines.append(f"{normalized(meta['name'])}=={meta['version']} --hash=sha256:{item['download_info']['archive_info']['hashes']['sha256']}")
        requirements.write_text("\n".join(lines)+"\n", encoding="utf-8")
        save(LOCK / "resolver-report.json", report)
    else:
        report = json.loads((LOCK / "resolver-report.json").read_text(encoding="utf-8"))
    wheelhouse = WORK / "wheelhouse"
    wheelhouse.mkdir(parents=True, exist_ok=True)
    run([PYTHON, "-m", "pip", "download", "--only-binary=:all:", "--require-hashes", "-r", requirements, "--dest", wheelhouse])
    run([PYTHON, "-m", "pip", "install", "--no-index", "--find-links", wheelhouse, "--require-hashes", "-r", requirements,
         "--report", WORK / "installed-report.json"])
    run([PYTHON, "-m", "pip", "check"])
    packages = inventory(report)
    info = json.loads(subprocess.check_output([str(PYTHON), "-c", "import json,platform,sys;print(json.dumps({'Version':sys.version,'Platform':platform.platform(),'Implementation':sys.implementation.name}))"], text=True))
    info["Executable"] = PYTHON.relative_to(ROOT).as_posix()
    pip_version = subprocess.check_output(
        [str(PYTHON), "-c", "from importlib.metadata import version; print(version('pip'))"],
        text=True,
    ).strip()
    save(provenance_path, dict(SchemaVersion=1, Status="reference-environment-only", NativeFrameworkSupport="not-implemented",
        RequestedFrameworkVersions=REQUESTED, Python=info, Pip=f"pip {pip_version}",
        RootRequirementsSha256=digest(COMPAT / "requirements.in"), RequirementsSha256=digest(requirements),
        ResolverReportSha256=digest(LOCK / "resolver-report.json"), Packages=packages,
        Reproduce="py -3.14 scripts/prepare-web-compat.py", Verify="py -3.14 scripts/prepare-web-compat.py --verify"))
    feature_inventory()
    print(f"Prepared CPython reference environment: {PYTHON} ({len(packages)} packages).")


if __name__ == "__main__":
    main()
