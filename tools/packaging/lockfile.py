from dataclasses import dataclass, field
import hashlib
import json
from pathlib import Path
import re
import tomllib

from product import digest, local_file


MODULE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
PACKAGE = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
DIGEST = re.compile(r"[0-9a-f]{64}")


class ProjectError(Exception):
    pass


def keys(value, section, required, optional=()):
    if not isinstance(value, dict):
        raise ProjectError(f"{section}: expected a TOML table")
    unknown = value.keys() - (set(required) | set(optional))
    if unknown:
        raise ProjectError(f"{section}: unknown keys {', '.join(sorted(unknown))}")
    missing = set(required) - value.keys()
    if missing:
        raise ProjectError(f"{section}: missing keys {', '.join(sorted(missing))}")


def string(value, label):
    if not isinstance(value, str) or not value.strip() or "\0" in value:
        raise ProjectError(f"{label}: expected a nonempty string")
    return value


def read_toml(path):
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (FileNotFoundError, IsADirectoryError, UnicodeError, tomllib.TOMLDecodeError) as error:
        raise ProjectError(f"{path}: {error}") from error


def resolve(root, name, label):
    try:
        return local_file(root, string(name, label))
    except (FileNotFoundError, ValueError) as error:
        raise ProjectError(f"{label}: {error}") from error


def schema(table, label):
    if type(table["schema_version"]) is not int or table["schema_version"] != 1:
        raise ProjectError(f"{label}: schema_version must be 1")


@dataclass(frozen=True)
class NativeModule:
    path: Path
    package: str
    requires: frozenset[str]
    sha256: str


@dataclass
class LockedSources:
    inputs: set[Path] = field(default_factory=set)
    contents: dict[Path, str] = field(default_factory=dict)
    bindings: dict[Path, Path] = field(default_factory=dict)
    inventory: Path | None = None
    native_modules: dict[str, NativeModule] = field(default_factory=dict)
    native_roots: set[Path] = field(default_factory=set)

    def verify(self):
        for path, expected in self.contents.items():
            if not path.is_file() or digest(path) != expected:
                raise ProjectError(f"{path}: content does not match the lockfile")
        for module, expected in self.bindings.items():
            if module.resolve() != expected or (module.with_suffix("") / "__init__.py").is_file():
                raise ProjectError(f"{module.stem}: import does not resolve to the locked source")


def record_source(root, entry, label, locked):
    path = resolve(root, entry["path"], f"{label}.path")
    expected = string(entry["sha256"], f"{label}.sha256")
    if not DIGEST.fullmatch(expected):
        raise ProjectError(f"{path}: invalid lockfile digest")
    if path in locked.inputs:
        raise ProjectError(f"{path}: duplicate lock entry")
    locked.inputs.add(path)
    locked.contents[path] = expected
    return path


def entries(table, name):
    value = table.get(name, [])
    if not isinstance(value, list):
        raise ProjectError(f"lockfile.{name}: expected a list of entries")
    return value


def record_inventory(path, root, locked):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != locked.contents[path]:
        raise ProjectError(f"{path}: content does not match the lockfile")
    try:
        inventory = json.loads(data)
    except (UnicodeError, json.JSONDecodeError) as error:
        raise ProjectError(f"lockfile.inventory: {error}") from error
    if not isinstance(inventory, dict) or not isinstance(inventory.get("roots"), list):
        raise ProjectError("lockfile.inventory: expected source roots")
    roots = {}
    for item in inventory["roots"]:
        if not isinstance(item, dict):
            raise ProjectError("lockfile.inventory: expected a source root record")
        name = Path(string(item.get("path"), "lockfile.inventory root"))
        directory = (path.parent / name).resolve()
        if (name.is_absolute() or ".." in name.parts or not directory.is_relative_to(root)
                or not directory.is_dir()):
            raise ProjectError(f"lockfile.inventory: unavailable source root {name}")
        identifier = string(item.get("id"), "lockfile.inventory root id")
        if identifier in roots:
            raise ProjectError(f"lockfile.inventory: duplicate source root {identifier}")
        roots[identifier] = directory

    files = inventory.get("files")
    if not isinstance(files, list):
        raise ProjectError("lockfile.inventory: expected source files")
    for item in files:
        if not isinstance(item, dict):
            raise ProjectError("lockfile.inventory: expected a source file record")
        identifier = string(item.get("root_id"), "lockfile.inventory file root")
        if identifier not in roots:
            raise ProjectError(f"lockfile.inventory: unknown source root {identifier}")
        source = resolve(roots[identifier], item.get("relative_path"), "lockfile.inventory source")
        expected = string(item.get("sha256"), "lockfile.inventory source digest")
        if not DIGEST.fullmatch(expected) or locked.contents.get(source, expected) != expected:
            raise ProjectError(f"{source}: conflicting or invalid inventory digest")
        locked.inputs.add(source)
        locked.contents[source] = expected


def source_root(root, package, name):
    value = Path(string(package["root"], f"{name}.root"))
    if value.is_absolute() or ".." in value.parts or not value.parts:
        raise ProjectError(f"{name}.root: expected a relative source directory")
    directory = root / value
    if directory.resolve() != directory or not directory.is_dir():
        raise ProjectError(f"{name}.root: expected a regular directory inside the project")
    return directory


def record_native_module(root, module, name, requires, directory, locked):
    qualified = string(module["name"], f"{name}.module.name")
    components = qualified.split(".")
    if not all(MODULE.fullmatch(part) for part in components) or qualified in locked.native_modules:
        raise ProjectError(f"{qualified}: invalid or duplicate Native module name")
    raw_path = root / string(module["path"], f"{name}.module.path")
    path = record_source(root, module, f"{name}.module", locked)
    stem = directory.joinpath(*components)
    source, package = stem.with_suffix(".py"), stem / "__init__.py"
    if raw_path != path or path not in (source, package):
        raise ProjectError(f"{path}: Native module {qualified} must match its path within {directory}")
    locked.native_modules[qualified] = NativeModule(path, name, frozenset(requires), locked.contents[path])


def verify_native_modules(locked):
    owners = {}
    for qualified, module in locked.native_modules.items():
        root, _, _ = qualified.partition(".")
        if owners.setdefault(root, module.package) != module.package:
            raise ProjectError(f"{root}: Native import root belongs to multiple locked packages")
        parent, _, _ = qualified.rpartition(".")
        if parent:
            ancestor = locked.native_modules.get(parent)
            if ancestor is None or ancestor.package != module.package or ancestor.path.name != "__init__.py":
                raise ProjectError(f"{qualified}: parent must be a locked Python package in {module.package}")


def load_lock(root, dependencies, *, native_service=False):
    keys(dependencies, "dependencies", ["lockfile"])
    lock = resolve(root, dependencies["lockfile"], "dependencies.lockfile")
    data_bytes = lock.read_bytes()
    try:
        data = tomllib.loads(data_bytes.decode("utf-8"))
    except (UnicodeError, tomllib.TOMLDecodeError) as error:
        raise ProjectError(f"{lock}: {error}") from error
    keys(data, "lockfile", ["schema_version"], ["source", "package", "inventory"])
    schema(data, "lockfile")
    locked = LockedSources(inputs={lock}, contents={lock: hashlib.sha256(data_bytes).hexdigest()})
    if "inventory" in data:
        inventory = data["inventory"]
        keys(inventory, "lockfile.inventory", ["path", "sha256"])
        locked.inventory = record_source(root, inventory, "lockfile.inventory", locked)
    for entry in entries(data, "source"):
        keys(entry, "lockfile.source", ["path", "sha256"])
        record_source(root, entry, "lockfile.source", locked)

    graph = {}
    names = set()
    for package in entries(data, "package"):
        keys(package, "lockfile.package", ["name", "version", "requires", "module"], ["root"] if native_service else [])
        name = string(package["name"], "lockfile.package.name")
        string(package["version"], f"{name}.version")
        if not PACKAGE.fullmatch(name) or name in graph:
            raise ProjectError(f"{name}: invalid or duplicate package name")
        requires = package["requires"]
        if not isinstance(requires, list) or any(not isinstance(dep, str) for dep in requires):
            raise ProjectError(f"{name}.requires: expected a list of package names")
        if len(requires) != len(set(requires)) or name in requires:
            raise ProjectError(f"{name}.requires: duplicate or self dependency")
        graph[name] = requires
        directory = source_root(root, package, name) if "root" in package else None
        if directory is not None:
            locked.native_roots.add(directory)
        modules = entries(package, "module")
        if not modules:
            raise ProjectError(f"{name}: expected at least one locked module")
        for module in modules:
            keys(module, f"{name}.module", ["name", "path", "sha256"])
            if directory is not None:
                record_native_module(root, module, name, requires, directory, locked)
                continue
            module_name = string(module["name"], f"{name}.module.name")
            if not MODULE.fullmatch(module_name) or module_name in names:
                raise ProjectError(f"{module_name}: invalid or duplicate module name")
            path = record_source(root, module, f"{name}.module", locked)
            if path.suffix != ".py":
                raise ProjectError(f"{path}: expected a Python source file")
            locked.bindings[root / f"{module_name}.py"] = path
            names.add(module_name)
    for name, requires in graph.items():
        for dep in requires:
            if dep not in graph:
                raise ProjectError(f"{name}: required package {dep} is missing from lockfile")
    verify_native_modules(locked)
    if locked.inventory:
        record_inventory(locked.inventory, root, locked)
    locked.verify()
    return locked
