import argparse
import ast
from dataclasses import asdict, dataclass
import json
import os
from pathlib import Path
import re
import sys
import tempfile

from build_cache import traced_build
from lockfile import (
    MODULE, LockedSources, ProjectError, keys, load_lock, read_toml,
    resolve, schema, string,
)
from product import HYBRID_ENGINE, TARGET, SourceError, build_platform, digest, run, syntax_diagnostic
from service import ServiceUnsupported, compile_service, plan_general_service, plan_service, service_inputs


DIAGNOSTIC = re.compile(r"^.+:\d+:\d+: (E\d{4}\b|SyntaxError:)", re.MULTILINE)
HYBRID_DIAGNOSTIC = re.compile(r"^.+\.py:\d+:\d+: ([^\n]+)")
NATIVE_UNSUPPORTED = {"E1601", "E1602", "E1603", "E1604", "E1607", "E1608", "E1631",
                      "E1632", "E1710", "E1720", "E1731", "E1760", "E1772", "E1784"}


class Unsupported(Exception):
    pass


@dataclass(frozen=True)
class ConsoleEntry:
    root: Path
    name: str


@dataclass(frozen=True)
class Project:
    manifest: Path
    entry: Path
    inputs: frozenset[Path]
    kind: str
    profile: str
    locked: LockedSources
    entry_object: str | None
    console: ConsoleEntry | None
    optimization: int
    service_module: str | None
    concurrency: str
    postgresql: str | None
    dotenv_disabled: bool


def console_entry(root, name, source_root):
    module, _, function = name.partition(":")
    parts = module.split(".")
    if not MODULE.fullmatch(function) or any(not MODULE.fullmatch(part) for part in parts):
        raise ProjectError("project.entry: expected a console module:function")
    relative = Path(string(source_root, "project.source_root"))
    if relative.is_absolute() or ".." in relative.parts:
        raise ProjectError("project.source_root must be inside the project")
    directory = (root / relative).resolve()
    if not directory.is_relative_to(root) or not directory.is_dir():
        raise ProjectError("project.source_root must be a directory inside the project")
    module_path = Path(*parts)
    package = module_path / "__init__.py"
    filename = package if (directory / package).is_file() else module_path.with_suffix(".py")
    return resolve(directory, str(filename), "project.entry"), ConsoleEntry(directory, name)


def load_project(manifest):
    manifest = manifest.resolve()
    root = manifest.parent
    data = read_toml(manifest)
    keys(data, "project file", ["schema_version", "project", "build"], ["dependencies", "service"])
    schema(data, "project file")
    project = data["project"]
    build = data["build"]
    keys(project, "project", ["name", "kind", "entry"], ["source_root"])
    keys(build, "build", ["profile", "target"], ["optimization"])
    string(project["name"], "project.name")
    kind = string(project["kind"], "project.kind")
    profile = string(build["profile"], "build.profile")
    if kind not in {"cli", "service"}:
        raise ProjectError("project.kind: expected cli or service")
    if profile not in {"native", "hybrid"}:
        raise ProjectError(f"build.profile: unsupported profile {profile!r}; expected native or hybrid")
    concurrency = "preserve"
    postgresql = None
    dotenv_disabled = False
    if "service" in data:
        if kind != "service" or profile != "native":
            raise ProjectError("[service] requires a Native service project")
        settings = data["service"]
        keys(settings, "service", ["concurrency"], ["postgresql", "dotenv"])
        if "dotenv" in settings:
            if settings["dotenv"] != "disabled":
                raise ProjectError("service.dotenv: expected disabled")
            dotenv_disabled = True
        postgresql = settings.get("postgresql")
        if postgresql is not None and postgresql not in ("trusted_plaintext", "verified_tls"):
            raise ProjectError("service.postgresql: expected trusted_plaintext or verified_tls")
        concurrency = string(settings["concurrency"], "service.concurrency")
        if concurrency not in {"preserve", "sequential"}:
            raise ProjectError("service.concurrency: expected preserve or sequential")
    if build["target"] != TARGET:
        raise ProjectError(f"build.target: expected {TARGET}")
    optimization = build.get("optimization", 2)
    if type(optimization) is not int or optimization not in {0, 2}:
        raise ProjectError("build.optimization: expected 0 or 2")
    name = string(project["entry"], "project.entry")
    entry_object = None
    service_module = None
    console = None
    if kind == "service":
        parts = name.split(":")
        module_parts = parts[0].split(".")
        if len(parts) != 2 or any(not MODULE.fullmatch(part) for part in (*module_parts, parts[1])):
            raise ProjectError("project.entry: expected module:object for a service")
        service_module, entry_object = parts
        module_path = Path(*module_parts)
        package = module_path / "__init__.py"
        name = str(package if (root / package).is_file() else module_path.with_suffix(".py"))
    if kind == "cli" and ":" in name:
        if profile != "hybrid":
            raise ProjectError("a console module:function entry requires the Hybrid profile")
        entry, console = console_entry(root, name, project.get("source_root", "."))
    else:
        if "source_root" in project:
            raise ProjectError("project.source_root requires a console module:function entry")
        entry = resolve(root, name, "project.entry")
    if entry.suffix != ".py" or (kind == "cli" and profile == "native" and entry.parent != root):
        raise ProjectError("project.entry: expected a Python file in the supported project directory")
    locked = (load_lock(root, data["dependencies"], native_service=kind == "service" and profile == "native")
              if "dependencies" in data else LockedSources())
    if locked.inventory and profile != "hybrid":
        raise ProjectError("lockfile.inventory requires the Hybrid profile")
    return Project(manifest, entry, frozenset({manifest, entry} | locked.inputs),
                   kind, profile, locked, entry_object, console, optimization, service_module, concurrency, postgresql,
                   dotenv_disabled)


def inspect_service(project, emit):
    from route_graph import DeclarationError, service_analyzer

    if project.kind != "service" or project.profile != "native":
        raise ProjectError("route inspection requires a Native service project")
    try:
        analyzer, graph = service_analyzer(project.manifest.parent, project.service_module, project.entry_object,
                                           locked=project.locked, postgresql=project.postgresql,
                                           dotenv_disabled=project.dotenv_disabled)
        if emit == "bindings":
            output = {"entry": graph.entry, "bindings": [
                {"method": route.method, "path": route.path, **asdict(route.http_plan()),
                 "json_body": asdict(route.json_plan(graph.models))}
                for route in graph.routes
            ]}
        elif emit == "schemas":
            output = {"entry": graph.entry, "sources": graph.sources, "models": [asdict(model) for model in graph.models]}
        elif emit == "responses":
            from response_projection import compile_response_plan

            output = {"entry": graph.entry, "responses": [
                {"method": route.method, "path": route.path, "plan": asdict(compile_response_plan(route, analyzer))}
                for route in graph.routes
            ]}
        elif emit == "ownership":
            from request_ownership import compile_service_boundary

            output = {"entry": graph.entry, "boundaries": [
                {"method": route.method, "path": route.path, **asdict(compile_service_boundary(route, analyzer))}
                for route in graph.routes
            ]}
        elif emit == "dependencies":
            from dependency_cache import compile_dependency_cache
            from dependency_graph import compile_dependency_graph

            dependencies = []
            for route in graph.routes:
                dependency_graph = compile_dependency_graph(route, analyzer)
                cache = compile_dependency_cache(dependency_graph)
                dependencies.append({
                    "method": route.method, "path": route.path, **asdict(dependency_graph),
                    "cache": {
                        "slots": [asdict(slot) for slot in cache.slots],
                        "uses": [{"path": use.occurrence.path, "slot": use.slot} for use in cache.uses],
                    },
                })
            output = {"entry": graph.entry, "dependencies": dependencies}
        elif emit == "state":
            from service_state import compile_state_plan

            output = {"entry": graph.entry, "state": asdict(compile_state_plan(graph, analyzer))}
        elif emit == "resources":
            from resource_lifetimes import compile_resource_plan

            output = {"entry": graph.entry, "resources": asdict(compile_resource_plan(graph, analyzer))}
        elif emit == "effects":
            from service_effects import compile_execution_plan

            output = {"entry": graph.entry, "concurrency": project.concurrency,
                      "effects": asdict(compile_execution_plan(graph, analyzer, concurrency=project.concurrency))}
        elif emit == "service-plan":
            from service_ir import compiler_input

            output = compiler_input(graph, analyzer, concurrency=project.concurrency)
        else:
            output = asdict(graph)
            del output["models"]
            for optional in ("middleware", "exception_handlers"):
                if not output[optional]:
                    del output[optional]
    except DeclarationError as error:
        raise Unsupported(str(error)) from error
    project.locked.verify()
    print(json.dumps(output, indent=2))


def verify_service_entry(project):
    with project.entry.open("rb") as source:
        try:
            module = ast.parse(source.read(), filename=str(project.entry))
        except SyntaxError as error:
            raise syntax_diagnostic(error) from error
    bindings = []
    for stmt in module.body:
        if isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            bindings.append(stmt.name)
        if isinstance(stmt, ast.Assign):
            bindings.extend(target.id for target in stmt.targets if isinstance(target, ast.Name))
        if isinstance(stmt, ast.AnnAssign) and stmt.value is not None and isinstance(stmt.target, ast.Name):
            bindings.append(stmt.target.id)
    if bindings.count(project.entry_object) != 1:
        raise ProjectError(
            f"{project.entry}: service entry {project.entry_object} must have one static binding"
        )


def compile_app(installation, project, command, output, cache_dir):
    if project.entry_object is not None:
        verify_service_entry(project)
    hybrid = project.profile == "hybrid"
    service = project.kind == "service"
    if service and hybrid:
        raise Unsupported(f"{project.entry}: Hybrid service builds are unavailable in this preview")
    legacy_services = (installation / "service/composed-shell.py").is_file()
    general_services = (installation / "service/generalized.a").is_file()
    if service and not (legacy_services or general_services):
        raise Unsupported(f"{project.entry}: Native service builds require the HTTP toolchain")
    if service and project.concurrency == "sequential" and not general_services:
        raise Unsupported(f"{project.manifest}: sequential execution requires the generalized Native host")
    if hybrid and not (installation / HYBRID_ENGINE).is_file():
        raise Unsupported(f"{project.entry}: Hybrid project builds require a Hybrid-enabled installation")
    build_platform(http=service)
    plan = None
    if service and general_services:
        try:
            plan = plan_general_service(project.manifest.parent, project.service_module,
                                        project.entry_object, project.concurrency, locked=project.locked,
                                        postgresql=project.postgresql, dotenv_disabled=project.dotenv_disabled)
        except ServiceUnsupported as error:
            if (project.locked.native_modules or project.concurrency != "preserve" or project.postgresql
                    or project.dotenv_disabled or not legacy_services
                    or project.entry.parent != project.manifest.parent):
                raise
            try:
                legacy = plan_service(installation, project.entry, project.entry_object)
            except ServiceUnsupported:
                raise error from None
            if not legacy[0]:
                raise
            plan = legacy
    elif service:
        if project.locked.native_modules or project.postgresql:
            raise Unsupported(f"{project.entry}: locked packages require the generalized Native host")
        if project.entry.parent != project.manifest.parent or project.entry.name == "__init__.py":
            raise Unsupported(f"{project.entry}: packaged services require the generalized Native host")
        plan = plan_service(installation, project.entry, project.entry_object)
    if command == "check":
        if service:
            with tempfile.TemporaryDirectory(prefix="pyrustc-check-") as directory:
                compile_service(installation, plan, Path(directory), None, project.optimization)
            diagnostics = f"verified {project.entry}:{project.entry_object} [native service]\n"
        else:
            diagnostics = invoke(installation, project, command)
        project.locked.verify()
        sys.stdout.write(diagnostics)
        return
    output = output.parent.resolve() / output.name
    planned_inputs = service_inputs(plan) if plan else {}
    if (output.suffix == ".py" or output in project.inputs or output in planned_inputs
            or output.is_relative_to(installation)):
        raise ProjectError("output cannot replace a project input or installed compiler file")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".pyrustc-build-", dir=output.parent) as temp:
        stage = Path(temp)
        executable = stage / "app"
        cache_status = None
        if cache_dir is not None:
            inputs = project.inputs | planned_inputs.keys()
            cache_status, result = traced_build(
                installation, project.manifest, cache_dir.resolve(), stage,
                executable, project.profile, project.optimization, inputs,
            )
            if result is not None and result.returncode:
                detail = result.stderr.strip() or "traced build failed"
                if result.returncode == 1:
                    if detail.startswith("P180-S02 "):
                        raise Unsupported(detail.removeprefix("P180-S02 "))
                    raise SourceError(detail.removeprefix("P180-S01 "))
                if result.returncode == 2:
                    raise ProjectError(detail.removeprefix("P180-P01 "))
                raise ValueError(detail.removeprefix("P180-E01 "))
        if cache_status is None or cache_status == "unavailable":
            if service:
                compile_service(installation, plan, stage, executable, project.optimization)
            else:
                if hybrid:
                    optimize = ("-O",) if project.optimization else ()
                else:
                    optimize = (f"-O{project.optimization}",)
                invoke(installation, project, command, *optimize, "-o", executable)
        with executable.open("rb") as stream:
            if stream.read(4) != b"\x7fELF" or not os.access(executable, os.X_OK):
                raise ValueError("build did not produce an executable ELF")
        project.locked.verify()
        if plan and any(digest(path) != expected for path, expected in service_inputs(plan).items()):
            raise ServiceUnsupported("service source changed during compilation")
        os.replace(executable, output)
    if cache_status:
        print(f"build cache {cache_status}")
    print(f"built {output}")


def invoke(installation, project, command, *options):
    entry = project.entry
    hybrid = project.profile == "hybrid"
    profile = ("--compat-native", "--target", TARGET) if hybrid else ()
    if project.locked.inventory:
        profile += ("--package-sources", project.locked.inventory)
    if project.console:
        profile += ("--console-entry", project.console.name)
        entry = project.console.root
    result = run(installation, command, entry, *profile, *options, cwd=entry.parent, hybrid=hybrid)
    if result.returncode:
        detail = result.stderr.strip() or "compiler failed without a diagnostic"
        located = DIAGNOSTIC.search(detail)
        if located:
            if located[1] in NATIVE_UNSUPPORTED:
                raise Unsupported(detail)
            if located[1] != "E1610":
                raise SourceError(detail)
        if hybrid:
            if detail.startswith("E1801 "):
                raise Unsupported(detail)
            located = HYBRID_DIAGNOSTIC.match(detail)
            if located:
                message = located[1]
                if message.startswith(("compat-native imports: SyntaxError:", "compat-native: SyntaxError:")):
                    raise SourceError(detail)
                if message.startswith("compat-native"):
                    raise Unsupported(detail)
                raise SourceError(detail)
        raise ValueError(detail)
    return result.stdout


def main():
    parser = argparse.ArgumentParser(prog="pyrustc", allow_abbrev=False)
    parser.add_argument("--version", action="store_true")
    commands = parser.add_subparsers(dest="command")
    for name in ("check", "build"):
        sub = commands.add_parser(name, allow_abbrev=False)
        sub.add_argument("--project", type=Path, required=True)
        if name == "build":
            sub.add_argument("-o", "--output", type=Path, required=True)
            sub.add_argument("--cache-dir", type=Path)
    installation = Path(__file__).resolve().parent
    development_inspector = (installation / "route_graph.py").is_file()
    if development_inspector:
        inspect = commands.add_parser("inspect", allow_abbrev=False)
        inspect.add_argument("--project", type=Path, required=True)
        inspect.add_argument("--emit", choices=("routes", "schemas", "bindings", "responses", "ownership",
                                                "dependencies", "state", "resources", "effects", "service-plan"),
                             required=True)
    args = parser.parse_args()
    if args.version == (args.command is not None):
        parser.error("select --version, check, build or inspect" if development_inspector
                     else "select --version, check or build")
    try:
        if args.version:
            release = json.loads((installation / "release.json").read_text(encoding="utf-8"))
            result = run(installation, "--version")
            if result.returncode:
                raise ValueError(result.stderr.strip())
            print(f"pyrustc {release['version']} ({TARGET})")
            print(result.stdout.strip())
        else:
            try:
                project = load_project(args.project)
            except ProjectError as error:
                path = f"{args.project.resolve()}: "
                raise ProjectError(path + str(error).removeprefix(path)) from error
            if args.command == "inspect":
                inspect_service(project, args.emit)
            else:
                compile_app(installation, project, args.command, getattr(args, "output", None),
                            getattr(args, "cache_dir", None))
    except SourceError as error:
        print(f"P180-S01 {error}", file=sys.stderr)
        return 1
    except (Unsupported, ServiceUnsupported) as error:
        print(f"P180-S02 {error}", file=sys.stderr)
        return 1
    except ProjectError as error:
        print(f"P180-P01 {error}", file=sys.stderr)
        return 2
    except (OSError, ValueError, KeyError) as error:
        print(f"P180-E01 {error}", file=sys.stderr)
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main())
