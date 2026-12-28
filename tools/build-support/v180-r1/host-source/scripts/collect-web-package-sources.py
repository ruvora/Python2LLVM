#!/usr/bin/env python3
"""Pin build-time stdlib/package sources without importing framework packages.

The isolated interpreter reads only explicit source roots and distribution
metadata. Extension modules are inventoried separately, never loaded as package
implementations. Collected Python source is not proof of native compilation.
"""
import sys
import os

# Ignore ambient PYTHONPATH and .pth/sitecustomize before importing collector
# dependencies or discovering roots. Python 3.14 initializes venv prefixes before
# site, so sysconfig still describes this exact reference environment with -S.
if not sys.flags.isolated or not sys.flags.no_site:
    raise SystemExit(os.spawnv(os.P_WAIT, sys.executable, [sys.executable, "-I", "-S", os.path.abspath(__file__), *sys.argv[1:]]))
sys.dont_write_bytecode = True

import argparse
import base64
import hashlib
import importlib.machinery
import importlib.metadata
import json
from pathlib import Path, PurePosixPath
import platform
import re
import shutil
import sysconfig
import tempfile


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_PROVENANCE = ROOT / "compat/web/locks/windows-cpython314/provenance.json"
DEFAULT_OUTPUT = ROOT / "target/web-compat/package-sources/inventory.json"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def normalized(name):
    return re.sub(r"[-_.]+", "-", name).lower()


def inside(path, root):
    path = Path(path).resolve(strict=True)
    require(path.is_relative_to(root), f"source path escapes explicit root {root}: {path}")
    return path


def pinned_file(relative):
    """Artifact locations in the existing lock are repository-relative."""
    path = Path(relative)
    require(not path.is_absolute() and ".." not in path.parts, f"lock artifact is not repository-relative: {relative}")
    return inside(ROOT / path, ROOT)


def kind(path):
    name = path.name.lower()
    if any(name.endswith(suffix.lower()) for suffix in importlib.machinery.EXTENSION_SUFFIXES) or name.endswith((".pyd", ".so")):
        return "binary-extension"
    if name.endswith((".dll", ".dylib")) or ".so." in name:
        return "native-library"
    if name.endswith((".pyc", ".pyo")):
        return "bytecode-not-source"
    if name.endswith(".py"):
        return "python-source"
    if name.endswith(".pyi"):
        return "python-stub"
    return "resource"


def extension_module_name(relative):
    parts = list(PurePosixPath(relative).parts)
    filename = parts.pop()
    for suffix in sorted(importlib.machinery.EXTENSION_SUFFIXES, key=len, reverse=True):
        if filename.endswith(suffix):
            filename = filename[:-len(suffix)]
            if filename != "__init__":
                parts.append(filename)
            return ".".join(parts) if parts and all(part.isidentifier() for part in parts) else None
    return None


def tree_digest(files):
    material = "".join(f"{item['root_id']}/{item['relative_path']}\0{item['sha256']}\n" for item in sorted(files, key=lambda item: (item["root_id"], item["relative_path"])))
    return hashlib.sha256(material.encode("utf-8")).hexdigest()


def copy_file(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    body = source.read_bytes()
    expected = hashlib.sha256(body).hexdigest()
    destination.write_bytes(body)
    require(sha256(destination) == expected, f"copy SHA256 mismatch: {destination}")
    return expected


def collect(arguments):
    require(sys.implementation.name == "cpython", "source collection requires the selected CPython interpreter")
    provenance_path = arguments.provenance.resolve(strict=True)
    provenance = json.loads(provenance_path.read_text(encoding="utf-8"))
    locked = {normalized(package["Name"]): package for package in provenance["Packages"]}
    require(len(locked) == len(provenance["Packages"]), "duplicate locked package names")
    stdlib = (arguments.stdlib_root or Path(sysconfig.get_path("stdlib"))).resolve(strict=True)
    site_roots = arguments.site_packages or [Path(sysconfig.get_path("purelib")), Path(sysconfig.get_path("platlib"))]
    site_roots = list(dict.fromkeys(path.resolve(strict=True) for path in site_roots))
    require(stdlib.is_dir() and all(root.is_dir() for root in site_roots), "source roots must be directories")
    arguments.output = arguments.output.resolve()
    arguments.output.parent.mkdir(parents=True, exist_ok=True)
    snapshot = Path(tempfile.mkdtemp(prefix="snapshot-", dir=arguments.output.parent)).resolve()
    records = []
    binaries = []
    roots = []
    seen = {}
    omitted = []

    def register_root(identifier, original, destination, origin_kind):
        destination.mkdir(parents=True, exist_ok=True)
        roots.append({"id": identifier, "path": os.path.relpath(destination, arguments.output.parent).replace("\\", "/"), "original_path": str(original), "kind": origin_kind})

    def collect_file(candidate, original_root, root_id, destination, package, record_hash=None):
        source = inside(candidate, original_root)
        require(source.is_file(), f"distribution record is not a file: {source}")
        relative = candidate.relative_to(original_root).as_posix()
        file_kind = kind(candidate)
        if file_kind == "bytecode-not-source" or "__pycache__" in candidate.parts:
            return
        digest = sha256(source)
        verified_record = False
        if record_hash is not None:
            mode, expected = record_hash.mode, record_hash.value
            actual = base64.urlsafe_b64encode(hashlib.new(mode, source.read_bytes()).digest()).rstrip(b"=").decode("ascii")
            require(actual == expected, f"installed file differs from locked wheel RECORD: {source}")
            verified_record = True
        if file_kind in ("binary-extension", "native-library"):
            # Preserve namespace layout even when a directory contains only
            # binary modules. The binary itself is never copied or imported.
            (destination / relative).parent.mkdir(parents=True, exist_ok=True)
            binaries.append({"path": str(source), "sha256": digest, "package": package, "kind": file_kind, "root_id": root_id, "module_name": extension_module_name(relative) if file_kind == "binary-extension" else None, "source_root": str(original_root), "relative_path": relative, "wheel_record_verified": verified_record, "loaded": False, "native_adapter_status": "pending"})
            return
        key = (root_id, relative)
        if key in seen:
            require(seen[key]["sha256"] == digest and seen[key]["package"] == package, f"conflicting distribution ownership for {relative}")
            return
        copied = destination / relative
        require(copy_file(source, copied) == digest, f"source changed during collection: {source}")
        item = {"root_id": root_id, "relative_path": relative, "sha256": digest, "kind": file_kind, "package": package, "original_path": str(source), "wheel_record_verified": verified_record}
        records.append(item)
        seen[key] = item

    stdlib_destination = snapshot / "roots/stdlib"
    register_root("stdlib", stdlib, stdlib_destination, "stdlib")
    # Never recurse through symlinks or an installed site-packages tree while
    # walking stdlib. Every candidate is checked against its declared root.
    for directory, names, filenames in os.walk(stdlib, followlinks=False):
        directory = Path(directory)
        names[:] = sorted(name for name in names if name not in ("__pycache__", "site-packages", ".git"))
        for name in names:
            inside(directory / name, stdlib)
        for filename in sorted(filenames):
            source = directory / filename
            # Keep stdlib sources/interfaces and resource files used by the
            # runtime. Executables/static archives are not Python source.
            if source.suffix.lower() in (".exe", ".lib", ".a", ".o", ".obj"):
                continue
            collect_file(source, stdlib, "stdlib", stdlib_destination, "cpython-stdlib")

    licenses = []
    for candidate in (Path(sys.base_prefix) / "LICENSE.txt", Path(sys.base_prefix) / "LICENSE", stdlib / "LICENSE.txt"):
        if candidate.is_file():
            destination = snapshot / "licenses/cpython/LICENSE.txt"
            digest = copy_file(candidate.resolve(), destination)
            licenses.append({"path": os.path.relpath(destination, arguments.output.parent).replace("\\", "/"), "sha256": digest, "original_path": str(candidate.resolve())})
            break
    require(licenses, "selected CPython distribution has no located license file; specify a traceable installation")
    packages = [{"name": "cpython-stdlib", "version": platform.python_version(), "source_tree_sha256": tree_digest([item for item in records if item["package"] == "cpython-stdlib"]), "provenance": {"origin": "selected-interpreter-installed-stdlib", "upstream": f"https://github.com/python/cpython/tree/v{platform.python_version()}/Lib", "upstream_archive_verified": False, "license_files": licenses}}]

    distributions = {}
    unlocked = []
    for root_index, source_root in enumerate(site_roots):
        identifier = f"site-packages-{root_index}"
        destination = snapshot / "roots" / identifier
        register_root(identifier, source_root, destination, "site-packages")
        for distribution in sorted(importlib.metadata.distributions(path=[str(source_root)]), key=lambda item: normalized(item.metadata["Name"])):
            name = normalized(distribution.metadata["Name"])
            if name not in locked:
                unlocked.append({"name": name, "version": distribution.version, "root": str(source_root), "collected": False})
                continue
            require(name not in distributions, f"duplicate installed distribution in explicit roots: {name}")
            expected = locked[name]
            require(distribution.version == expected["Version"], f"installed version differs from lock: {name} {distribution.version} != {expected['Version']}")
            wheel = pinned_file(expected["Wheel"]["LocalPath"])
            require(expected["Wheel"]["Verified"] and sha256(wheel) == expected["Wheel"]["Sha256"], f"locked wheel SHA256 differs: {wheel}")
            for archive in expected["SourceArchives"]:
                require(archive["Verified"] and sha256(pinned_file(archive["LocalPath"])) == archive["Sha256"], f"locked source archive SHA256 differs: {name}")
            package_licenses = []
            for index, license in enumerate(expected["LicenseFiles"]):
                original = pinned_file(license["Path"])
                require(sha256(original) == license["Sha256"], f"locked license SHA256 differs: {original}")
                copied = snapshot / "licenses" / f"{name}-{distribution.version}" / f"{index}-{original.name}"
                copy_file(original, copied)
                package_licenses.append({"path": os.path.relpath(copied, arguments.output.parent).replace("\\", "/"), "sha256": license["Sha256"], "original_path": str(original)})
            require(distribution.files is not None, f"installed distribution lacks a file inventory: {name}")
            for file in sorted(distribution.files, key=str):
                relative = PurePosixPath(str(file).replace("\\", "/"))
                if relative.is_absolute() or ".." in relative.parts:
                    omitted.append({"package": name, "path": str(file), "reason": "distribution entry outside explicit site-packages root; not read or copied"})
                    continue
                candidate = source_root.joinpath(*relative.parts)
                collect_file(candidate, source_root, identifier, destination, name, file.hash)
            package_files = [item for item in records if item["package"] == name]
            packages.append({"name": name, "version": distribution.version, "source_tree_sha256": tree_digest(package_files), "source_roots": [identifier], "provenance": {"locked_distribution": expected, "license_files": package_licenses}})
            distributions[name] = distribution.version
    require(set(distributions) == set(locked), f"locked packages absent from explicit site-packages roots: {sorted(set(locked) - set(distributions))}")

    # CPython's platform extensions need their own future native adapters. Read
    # their bytes for inventory only; never import _sqlite3, SSL, etc. here.
    extension_root = Path(sys.base_prefix) / ("DLLs" if sys.platform == "win32" else f"lib/python{sys.version_info.major}.{sys.version_info.minor}/lib-dynload")
    if extension_root.is_dir():
        extension_root = extension_root.resolve()
        known_binaries = {item["path"] for item in binaries}
        for candidate in sorted(extension_root.iterdir()):
            if candidate.is_file() and kind(candidate) in ("binary-extension", "native-library"):
                candidate = inside(candidate, extension_root)
                if str(candidate) not in known_binaries:
                    binaries.append({"path": str(candidate), "sha256": sha256(candidate), "package": "cpython-stdlib", "kind": kind(candidate), "root_id": "stdlib", "module_name": extension_module_name(candidate.name) if kind(candidate) == "binary-extension" else None, "source_root": str(extension_root), "relative_path": candidate.name, "wheel_record_verified": False, "loaded": False, "native_adapter_status": "pending"})
    inventory = {
        "schema_version": 1,
        "status": "build-time-source-inventory-only",
        "native_framework_support": False,
        "binary_extensions_loaded": False,
        "collector": {"python": platform.python_version(), "implementation": sys.implementation.name, "executable": sys.executable, "isolated": bool(sys.flags.isolated), "site_disabled": bool(sys.flags.no_site), "ambient_pythonpath_ignored": True, "script_sha256": sha256(__file__)},
        "lock_provenance": {"path": str(provenance_path), "sha256": sha256(provenance_path)},
        "roots": roots,
        "files": sorted(records, key=lambda item: (item["root_id"], item["relative_path"])),
        "packages": sorted(packages, key=lambda item: item["name"]),
        "source_tree_sha256": tree_digest(records),
        "binary_extensions": sorted(binaries, key=lambda item: item["path"]),
        "interpreter_builtins": [{"name": name, "native_adapter_status": "pending-no-python-source"} for name in sorted(sys.builtin_module_names)],
        "unlocked_distributions_not_collected": unlocked,
        "outside_root_distribution_entries_not_collected": omitted,
    }
    arguments.output.write_text(json.dumps(inventory, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps({"status": inventory["status"], "output": str(arguments.output), "inventory_sha256": sha256(arguments.output), "files": len(records), "packages": len(packages), "binary_extensions": len(binaries), "native_framework_support": False}))


def verify(path):
    path = path.resolve(strict=True)
    inventory = json.loads(path.read_text(encoding="utf-8"))
    require(inventory["schema_version"] == 1 and inventory["native_framework_support"] is False, "unexpected inventory schema/support claim")
    roots = {item["id"]: (path.parent / item["path"]).resolve(strict=True) for item in inventory["roots"]}
    require(len(roots) == len(inventory["roots"]), "duplicate root identifiers")
    for item in inventory["files"]:
        relative = PurePosixPath(item["relative_path"])
        require(not relative.is_absolute() and ".." not in relative.parts, "inventory path traversal")
        candidate = inside(roots[item["root_id"]].joinpath(*relative.parts), roots[item["root_id"]])
        require(sha256(candidate) == item["sha256"], f"collected source SHA256 differs: {candidate}")
    require(tree_digest(inventory["files"]) == inventory["source_tree_sha256"], "source tree digest differs")
    for package in inventory["packages"]:
        require(tree_digest([item for item in inventory["files"] if item["package"] == package["name"]]) == package["source_tree_sha256"], f"package tree digest differs: {package['name']}")
        for license in package["provenance"]["license_files"]:
            require(sha256(path.parent / license["path"]) == license["sha256"], f"license SHA256 differs: {license['path']}")
    for binary in inventory["binary_extensions"]:
        require(binary["loaded"] is False, "an inventoried extension was marked loaded")
        require(sha256(inside(binary["path"], Path(binary["source_root"]).resolve(strict=True))) == binary["sha256"], f"binary inventory SHA256 differs: {binary['path']}")
    print(json.dumps({"status": "verified", "files": len(inventory["files"]), "packages": len(inventory["packages"]), "binary_extensions": len(inventory["binary_extensions"]), "inventory_sha256": sha256(path), "native_framework_support": False}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provenance", type=Path, default=DEFAULT_PROVENANCE)
    parser.add_argument("--stdlib-root", type=Path)
    parser.add_argument("--site-packages", type=Path, action="append", help="explicit distribution roots; repeat in resolution order")
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--verify", action="store_true", help="verify an existing inventory without executing collected code")
    arguments = parser.parse_args()
    if arguments.verify:
        verify(arguments.output)
    else:
        collect(arguments)


if __name__ == "__main__":
    main()
