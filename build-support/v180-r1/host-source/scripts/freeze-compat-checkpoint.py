"""Copy and hash a reviewable source checkpoint for native compatibility tests."""
from __future__ import annotations
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def relative_input(value: str, label: str) -> Path:
    """Accept one portable relative spelling on both Windows and Linux."""
    if (not isinstance(value, str) or not value or "\\" in value or "\0" in value
            or PurePosixPath(value).is_absolute() or PureWindowsPath(value).drive
            or any(part in ("", ".", "..") or ":" in part for part in value.split("/"))):
        raise ValueError(f"{label} must be a portable relative path without parent traversal: {value!r}")
    return Path(*value.split("/"))


def sha_field(value: object, label: str) -> str:
    if not isinstance(value, str) or len(value) != 64 or any(c not in "0123456789abcdefABCDEF" for c in value):
        raise ValueError(f"invalid SHA256 for {label}")
    return value.lower()


def inventory_tree(files: list[dict]) -> str:
    material = "".join(f"{row['root_id']}/{row['relative_path']}\0{row['sha256'].lower()}\n"
                       for row in sorted(files, key=lambda row: (row["root_id"], row["relative_path"])))
    return hashlib.sha256(material.encode("utf-8")).hexdigest()


def checked_source(candidate: Path, root: Path) -> Path:
    canonical = candidate.resolve(strict=True)
    if not canonical.is_relative_to(root) or not canonical.is_file():
        raise ValueError(f"package input escapes its declared source root: {candidate}")
    return canonical


def package_source_plan(inventory: Path) -> tuple[dict, list[tuple[Path, Path, str]], set[Path]]:
    """Validate the pinned records without importing or walking package code.

    Preserve relative root/license layout so inventory.json itself can be
    copied unchanged. Binary records remain metadata and never become files.
    """
    inventory = inventory.resolve(strict=True)
    base = inventory.parent
    data = json.loads(inventory.read_bytes())
    if data.get("schema_version") != 1:
        raise ValueError("package source inventory schema must be 1")
    for name in ("roots", "files", "packages", "binary_extensions"):
        if not isinstance(data.get(name), list):
            raise ValueError(f"package source inventory requires array {name}")
    roots = {}
    root_paths = set()
    directories = set()
    for row in data["roots"]:
        identifier = row.get("id")
        if not isinstance(identifier, str) or not identifier or identifier in roots:
            raise ValueError("empty or duplicate package source root id")
        relative = relative_input(row.get("path"), "inventory root")
        root = (base / relative).resolve(strict=True)
        if not root.is_dir() or not root.is_relative_to(base) or root in root_paths:
            raise ValueError("inventory root escapes inventory directory or duplicates a canonical root")
        roots[identifier] = (root, relative)
        root_paths.add(root)
        directories.add(relative)
    planned = {}
    seen = set()

    def add(source: Path, relative: Path, expected: str, root: Path) -> None:
        expected = sha_field(expected, str(relative))
        if relative == Path("inventory.json") or relative == Path("package-inputs.json"):
            raise ValueError("package input collides with bundle metadata")
        canonical = checked_source(source, root)
        previous = planned.get(relative)
        if previous is not None and previous[1] != expected:
            raise ValueError(f"conflicting package input records: {relative}")
        if hashlib.sha256(canonical.read_bytes()).hexdigest() != expected:
            raise ValueError(f"package source SHA256 mismatch: {relative}")
        planned[relative] = (source, expected)

    for row in data["files"]:
        identifier = row.get("root_id")
        if identifier not in roots:
            raise ValueError("package file refers to an unknown root")
        relative = relative_input(row.get("relative_path"), "inventory file")
        key = (identifier, relative)
        if key in seen:
            raise ValueError("duplicate package source file")
        seen.add(key)
        # These are intentionally excluded from Docker contexts and must not
        # silently disappear from an otherwise reproducible source bundle.
        if relative.suffix.lower() in (".exe", ".pdb", ".pyc", ".pyo", ".pyd", ".dll", ".so", ".dylib") or "__pycache__" in relative.parts:
            raise ValueError(f"executable/binary input must remain inventoried metadata: {relative}")
        root, destination = roots[identifier]
        add(root / relative, destination / relative, row.get("sha256"), root)
    if inventory_tree(data["files"]) != sha_field(data.get("source_tree_sha256"), "source tree"):
        raise ValueError("package source tree SHA256 mismatch")
    packages = set()
    for package in data["packages"]:
        name = package.get("name")
        if not isinstance(name, str) or not name or name in packages:
            raise ValueError("empty or duplicate package identity")
        packages.add(name)
        if inventory_tree([row for row in data["files"] if row.get("package") == name]) != sha_field(package.get("source_tree_sha256"), name):
            raise ValueError(f"package tree SHA256 mismatch: {name}")
        for license in package.get("provenance", {}).get("license_files", []):
            relative = relative_input(license.get("path"), "package license")
            add(base / relative, relative, license.get("sha256"), base)
    for binary in data["binary_extensions"]:
        if binary.get("loaded", False) is not False:
            raise ValueError("inventoried binary was marked loaded")
        sha_field(binary.get("sha256"), "binary metadata")
        identifier = binary.get("root_id")
        if identifier not in roots:
            raise ValueError("relocatable binary metadata requires a declared root_id")
        relative = relative_input(binary.get("relative_path"), "binary metadata")
        # Empty namespace/package directories are legitimate discovery inputs;
        # creating a directory never fabricates an executable binary module.
        directories.add(roots[identifier][1] / relative.parent)
    return data, [(source, relative, digest) for relative, (source, digest) in sorted(planned.items(), key=lambda item: item[0].as_posix())], directories


def freeze_package_sources(inventory: Path, context: Path) -> tuple[dict, list[dict]]:
    original = inventory.resolve(strict=True)
    original_bytes = original.read_bytes()
    data, plan, directories = package_source_plan(original)
    bundle_relative = Path("build-inputs/package-sources")
    bundle = context / bundle_relative
    bundle.mkdir(parents=True, exist_ok=False)
    records = []
    for relative in sorted(directories, key=lambda path: path.as_posix()):
        (bundle / relative).mkdir(parents=True, exist_ok=True)
    for source, relative, expected in plan:
        canonical = source.resolve(strict=True)
        body = source.read_bytes()
        if hashlib.sha256(body).hexdigest() != expected:
            raise ValueError(f"package source changed while snapshotting: {relative}")
        target = bundle / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(body)
        if target.read_bytes() != body or source.resolve(strict=True) != canonical or source.read_bytes() != body:
            raise ValueError(f"package source changed while snapshotting: {relative}")
        records.append({"Path": (bundle_relative / relative).as_posix(), "Sha256": expected, "Bytes": len(body)})
    if original.read_bytes() != original_bytes:
        raise ValueError("package inventory changed while snapshotting")
    (bundle / "inventory.json").write_bytes(original_bytes)
    inventory_sha = hashlib.sha256(original_bytes).hexdigest()
    records.append({"Path": (bundle_relative / "inventory.json").as_posix(), "Sha256": inventory_sha, "Bytes": len(original_bytes)})
    package_info = {
        "Scope": "Verified build-time source input only; original framework compilation/execution is a separate gate",
        "OriginalInventorySha256": inventory_sha,
        "Inventory": (bundle_relative / "inventory.json").as_posix(),
        "InventoryBytesPreserved": True, "SourceTreeSha256": data["source_tree_sha256"],
        "Files": len(data["files"]), "Packages": len(data["packages"]),
        "PythonStubFiles": sum(row.get("kind") == "python-stub" for row in data["files"]),
        "BinaryExtensionsInventoried": len(data["binary_extensions"]),
        "BinaryExtensionsCopied": 0, "OriginalFrameworksExecuted": False,
        "Directories": [path.as_posix() for path in sorted(directories, key=lambda path: path.as_posix())],
        "FilesCopied": records.copy(),
    }
    material = json.dumps(package_info, indent=2) + "\n"
    ledger = bundle / "package-inputs.json"
    ledger.write_text(material, encoding="utf-8")
    records.append({"Path": (bundle_relative / "package-inputs.json").as_posix(), "Sha256": hashlib.sha256(ledger.read_bytes()).hexdigest(), "Bytes": ledger.stat().st_size})
    # Re-read the relocated relative inventory. No original source path is
    # consulted by this verification; absolute paths remain provenance only.
    package_source_plan(bundle / "inventory.json")
    return {key: value for key, value in package_info.items() if key not in ("FilesCopied", "Directories")}, records


def workspace_paths() -> set[Path]:
    roots = [
        "compiler", "runtime", "sdk-example", "web-runtime", "web-db",
        "web-compat-core", "web-compat-runtime", "web-compat-server", "compat", "scripts", "examples", "benchmarks",
    ]
    roots = [name for name in roots if (ROOT / name).is_dir()]
    listed = subprocess.run([
        "rg", "--files", "--hidden", "-g", "!**/__pycache__/**",
        "-g", "!**/*.pyc", "-g", "!**/*.exe", "-g", "!**/*.pdb", *roots,
    ], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8")
    paths = {Path(name) for name in listed.stdout.splitlines()}
    paths.update(path.relative_to(ROOT) for path in ROOT.glob("*.md"))
    paths.update(path.relative_to(ROOT) for path in ROOT.glob("native_*_reference.py"))
    paths.update(Path(name) for name in (
        "Cargo.toml", "Cargo.lock", "Dockerfile", "rust-toolchain.toml",
        ".dockerignore", ".cargo/config.toml",
    ) if (ROOT / name).is_file())
    return paths


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--package-sources", type=Path, metavar="INVENTORY", help="copy verified relative package sources/stubs into the build context")
    args = parser.parse_args()
    destination = args.destination.resolve()
    if not destination.is_relative_to((ROOT / "target").resolve()) or destination.exists():
        raise SystemExit("Checkpoint must be a new directory inside this workspace's target")
    paths = workspace_paths()
    context = destination / "context"
    context.mkdir(parents=True)
    records = []
    for path in sorted(paths, key=lambda path: path.as_posix()):
        source = ROOT / path
        if not source.resolve().is_relative_to(ROOT):
            raise SystemExit(f"Source escapes workspace: {path}")
        data = source.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        target = context / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
        if target.read_bytes() != data or source.read_bytes() != data:
            raise SystemExit(f"Source changed while snapshotting: {path}")
        records.append({"Path": path.as_posix(), "Sha256": digest, "Bytes": len(data)})
    # A manifest and its lockfile can be updated between individual copies.
    # Check every source against the captured digest once the workspace copy ends.
    current_paths = workspace_paths()
    changed = {path.as_posix() for path in paths ^ current_paths}
    changed.update(record["Path"] for record in records
                   if Path(record["Path"]) in current_paths and
                   hashlib.sha256((ROOT / record["Path"]).read_bytes()).hexdigest() != record["Sha256"])
    if changed:
        raise SystemExit(f"Workspace source changed during checkpoint: {', '.join(sorted(changed))}")
    package_inputs = None
    if args.package_sources is not None:
        package_inputs, package_records = freeze_package_sources(args.package_sources, context)
        records.extend(package_records)
    records.sort(key=lambda row: row["Path"])
    now = datetime.now(timezone.utc).isoformat()
    ledger = {
        "CreatedUtc": now,
        "Scope": "Frozen native compatibility implementation; original framework execution is a separate gate",
        "Files": records,
    }
    if package_inputs is not None:
        ledger["PackageSources"] = package_inputs
    manifest = destination / "source-inputs.json"
    manifest.write_text(json.dumps(ledger, indent=2) + "\n", encoding="utf-8")
    result = {
        "CreatedUtc": now, "Status": "awaiting-verification",
        "Scope": ledger["Scope"], "NativeFrameworkSupportDemonstrated": False,
        "OriginalFrameworksExecuted": False, "Files": len(records),
        "InputManifestSha256": hashlib.sha256(manifest.read_bytes()).hexdigest(),
    }
    if package_inputs is not None:
        result["PackageSources"] = package_inputs
    (destination / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"checkpoint": str(destination), **result}))


if __name__ == "__main__":
    main()
