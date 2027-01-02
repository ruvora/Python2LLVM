import argparse
from contextlib import contextmanager
import fcntl
import json
from pathlib import Path
import os
import shutil
import sys
import tempfile

from product import (COMPOSED_SERVICE_FILES, ENGINE, GENERAL_HTTP_CLIENT_HOST, GENERAL_HTTP_HOST, GENERAL_IO_HOST, GENERAL_POSTGRESQL_TLS_HOST, GENERAL_SERVICE_HOST,
                     GENERAL_SERVICE_MODULES, HYBRID_ENGINE, POSTGRESQL_LINKER, POSTGRESQL_LINKER_FILES,
                     SERVICE_FILES, TARGET, V110_GENERAL_SERVICE_MODULES, VERSION, build_platform, digest, run)


MANIFEST = "release.json"
PAYLOAD_FILES = frozenset({
    "pyrustc", "cli.py", "lockfile.py", "build_cache.py", "product.py", "service.py", "service_contract.py",
    ENGINE, "lib/libLLVM.so.19.1",
})


def hybrid_file(name):
    path = Path(name)
    return (path.as_posix() == name and ".." not in path.parts
            and (name == HYBRID_ENGINE or name.startswith(("hybrid/deps/", "hybrid/sysroot/lib/"))))


def verify(root):
    if (root / MANIFEST).is_symlink():
        raise ValueError("release manifest must be a regular file")
    manifest = json.loads((root / MANIFEST).read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or manifest.get("target") != TARGET:
        raise ValueError("invalid payload platform")
    version = manifest.get("version")
    files = manifest.get("files")
    if not isinstance(version, str) or not VERSION.fullmatch(version):
        raise ValueError("invalid payload version")
    if not isinstance(files, dict) or not PAYLOAD_FILES <= files.keys():
        raise ValueError("invalid payload file list")
    extra = files.keys() - PAYLOAD_FILES
    hybrid = {name for name in extra if hybrid_file(name)}
    service = extra - hybrid
    if hybrid and HYBRID_ENGINE not in hybrid:
        raise ValueError("Hybrid payload is missing its compiler")
    linker = service & POSTGRESQL_LINKER_FILES
    if linker and (linker != POSTGRESQL_LINKER_FILES
                   or not {GENERAL_SERVICE_HOST, GENERAL_HTTP_HOST, GENERAL_IO_HOST} <= service):
        raise ValueError("incomplete PostgreSQL linker or service hosts")
    service -= linker
    # Use the published module inventory when activating an older release.
    if version in {"v1.1.0", "v1.1.0-hybrid"}:
        modules = V110_GENERAL_SERVICE_MODULES
    elif version in {"v1.2.0", "v1.2.0-hybrid", "v1.3.0", "v1.3.0-hybrid"}:
        modules = tuple(module for module in GENERAL_SERVICE_MODULES if module not in {"asyncpg_compat", "middleware_plan", "httpx_compat"})
    elif version in {"v1.4.0", "v1.4.0-hybrid"}:
        modules = tuple(module for module in GENERAL_SERVICE_MODULES if module not in {"middleware_plan", "httpx_compat"})
    else:
        modules = GENERAL_SERVICE_MODULES
    generalized = {GENERAL_SERVICE_HOST, *(f"{module}.py" for module in modules)}
    generalized.update(service & {GENERAL_HTTP_HOST, GENERAL_IO_HOST, GENERAL_POSTGRESQL_TLS_HOST, GENERAL_HTTP_CLIENT_HOST})
    if service not in (set(), SERVICE_FILES, generalized, COMPOSED_SERVICE_FILES | generalized,
                       SERVICE_FILES | generalized):
        raise ValueError("invalid service payload file list")
    for name, expected in files.items():
        path = root / name
        if path.resolve() != path or not path.is_file() or digest(path) != expected:
            raise ValueError(f"payload integrity check failed for {name}")
    executables = ["pyrustc", ENGINE] + ([HYBRID_ENGINE] if hybrid else [])
    if linker:
        executables.append(POSTGRESQL_LINKER)
    if any(not os.access(root / name, os.X_OK) for name in executables):
        raise ValueError("payload executables must have execute permission")
    return manifest


@contextmanager
def install_lock(root):
    root.mkdir(parents=True, exist_ok=True)
    with (root / ".install.lock").open("a") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def activate(prefix, root, version):
    launcher = prefix / "bin/pyrustc"
    relative = "../share/pyrustc/current/pyrustc"
    if launcher.is_symlink():
        if os.readlink(launcher) != relative:
            raise ValueError("existing bin/pyrustc belongs to another installation")
    elif launcher.exists():
        raise ValueError("existing bin/pyrustc belongs to another installation")
    current = root / "current"
    if current.exists() and not current.is_symlink():
        raise ValueError("existing current is not a version symlink")
    launcher.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".activate-", dir=root) as temp:
        candidate = Path(temp) / "current"
        candidate.symlink_to(f"versions/{version}")
        os.replace(candidate, current)
    if not launcher.is_symlink():
        launcher.symlink_to(relative)


def probe(root):
    if (root / "service/composed-shell.py").is_file():
        build_platform(http=True)
    for hybrid in (False, True) if (root / HYBRID_ENGINE).is_file() else (False,):
        result = run(root, "--version", hybrid=hybrid)
        if result.returncode:
            raise ValueError(f"compiler startup failed: {result.stderr.strip()}")


def install(prefix, bundle, rollback):
    build_platform()
    root = prefix / "share/pyrustc"
    versions = root / "versions"
    if rollback is None:
        manifest = verify(bundle)
        version = manifest["version"]
    else:
        if not VERSION.fullmatch(rollback):
            raise ValueError("invalid rollback version")
        version = rollback
    with install_lock(root):
        versions.mkdir(exist_ok=True)
        installed = versions / version
        if installed.is_symlink():
            raise ValueError("version directory must not be a symlink")
        if rollback is not None:
            if verify(installed)["version"] != version:
                raise ValueError("installed version differs from rollback target")
            probe(installed)
        elif installed.exists():
            if verify(installed) != manifest:
                raise ValueError("existing version differs from the supplied payload")
            probe(installed)
        else:
            with tempfile.TemporaryDirectory(prefix=".install-", dir=versions) as temp:
                stage = Path(temp) / version
                stage.mkdir()
                for name in sorted(manifest["files"].keys() | {MANIFEST}):
                    destination = stage / name
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(bundle / name, destination)
                if verify(stage) != manifest:
                    raise ValueError("payload changed during copying")
                probe(stage)
                os.replace(stage, installed)
        activate(prefix, root, version)
    return version


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bundle", type=Path, required=True, help=argparse.SUPPRESS)
    parser.add_argument("--prefix", type=Path, default=Path.home() / ".local")
    parser.add_argument("--rollback", metavar="VERSION")
    args = parser.parse_args()
    try:
        version = install(args.prefix.resolve(), args.bundle.resolve(), args.rollback)
    except (OSError, ValueError) as error:
        print(f"P180-I01 {error}", file=sys.stderr)
        return 3
    print(f"pyrustc {version} active")
    return 0


if __name__ == "__main__":
    sys.exit(main())
