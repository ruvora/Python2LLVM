import ast
from dataclasses import dataclass
from collections.abc import Callable
from functools import partial
import hashlib
import json
import os
import re
import runpy
import subprocess

from product import (GENERAL_HTTP_CLIENT_HOST, GENERAL_HTTP_HOST, GENERAL_IO_HOST, GENERAL_POSTGRESQL_TLS_HOST,
                     GENERAL_SERVICE_HOST, POSTGRESQL_LINKER,
                     POSTGRESQL_LINKER_FILES, digest, local_file, run, syntax_diagnostic)
from service_contract import ServiceUnsupported, verify_composed


@dataclass(frozen=True)
class Guest:
    name: str
    source: str
    adapt: Callable[[str], str]
    timer: str | None = None


@dataclass(frozen=True)
class GeneralServicePlan:
    wire: bytes
    inputs: dict
    verified_tls: bool = False


def service_sources(entry, symbol):
    inputs = {}

    def read(path):
        data = path.read_bytes()
        inputs[path] = hashlib.sha256(data).hexdigest()
        return data.decode("utf-8")

    source = read(entry)
    tree = parse_source(entry, source)
    declaration = next((node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == symbol), None)
    if declaration is None:
        if symbol != "app":
            raise ServiceUnsupported("expected a supported FastAPI application or factory")
        return True, {"app.py": source}, inputs
    if symbol != "create_app" and any(isinstance(node, ast.Name) and node.id == symbol
                                     for node in ast.walk(tree)):
        raise ServiceUnsupported("the factory name shadows a binding", node=declaration, path=entry, source=source)

    def relative_imports(statements):
        return [node for node in statements if isinstance(node, ast.ImportFrom) and node.level != 0]

    def imported(node, path, text):
        if node.level != 1 or not node.module or not node.module.isidentifier() or len(node.names) != 1:
            raise ServiceUnsupported("expected one project-local module import", node=node, path=path, source=text)
        try:
            return local_file(entry.parent, f"{node.module}.py")
        except (FileNotFoundError, ValueError) as error:
            raise ServiceUnsupported(f"missing local module {node.module}", node=node, path=path, source=text) from error

    modules = {}
    dependency = None
    for node in relative_imports(tree.body):
        path = imported(node, entry, source)
        aliases = {"stock_router": "stock", "reservation_router": "reservations"}
        role = aliases.get(node.names[0].asname)
        if role is None or role in modules:
            raise ServiceUnsupported("unsupported inventory router binding", node=node, path=entry, source=source)
        text = read(path)
        router = parse_source(path, text)
        imports = relative_imports(router.body)
        if len(imports) != 1:
            raise ServiceUnsupported("expected one request dependency import", path=path)
        current = imported(imports[0], path, text)
        if dependency is not None and dependency != current:
            raise ServiceUnsupported("the two routers must share their request dependency",
                                     node=imports[0], path=path, source=text)
        dependency = current
        node.module = role
        imports[0].module = "dependencies"
        modules[role] = ast.unparse(router)
    if set(modules) != {"stock", "reservations"}:
        raise ServiceUnsupported("expected a lookup router and a reservation router")
    declaration.name = "create_app"
    sources = {f"{role}.py": text for role, text in modules.items()}
    dependency_source = read(dependency)
    parse_source(dependency, dependency_source)
    sources.update({"app.py": ast.unparse(tree), "dependencies.py": dependency_source})
    return False, sources, inputs


def parse_source(path, source):
    try:
        return ast.parse(source, filename=str(path))
    except SyntaxError as error:
        raise syntax_diagnostic(error) from error


def adapter(scripts, name):
    return runpy.run_path(str(scripts / f"build-v178-http-{name}.py"))


def inventory_guests(scripts, sources):
    lowerer = adapter(scripts, "a3-stock")
    plan = lowerer["load"](sources)
    suffix = plan[1].removeprefix(plan[0])
    if suffix != plan[1] and suffix and "/" not in suffix:
        raise ServiceUnsupported("overlapping lookup and reservation routes")
    return [Guest("inventory", lowerer["lower"](plan), partial(lowerer["link_ir"], plan=plan))]


def composed_guests(scripts, source):
    order = adapter(scripts, "a3-order")
    path, name, fields, result, projection = order["analyze"](source)
    guests = [Guest("order", order["lower"](name, fields, result, projection),
                   partial(order["adapt"], path=path, projection=projection))]
    context = adapter(scripts, "a3-context")
    path, health, reply, fields, delay, target = context["plan"](source)
    timer = (f"async def {target}(payload: bytes) -> bytes:\n"
             f'    owned = payload + b""\n    await __pyrustc_http_sleep({delay})\n    return owned\n')
    guests.append(Guest("context", context["core"](fields, ("token",)),
                        partial(context["adapt"], path=path, health_path=health,
                                health_reply=reply, headers=()), timer))
    protect = adapter(scripts, "a5-protected")
    path, auth, endpoint, outcomes, rows = protect["analyze"](source)
    guests.append(Guest("authorization", protect["lower"](auth, endpoint, outcomes, rows),
                        partial(protect["adapt"], path=path, rows=rows)))
    headers = adapter(scripts, "a4-headers")
    path, body, values = headers["analyze"](source)
    literal = headers["A1"]["owned_literal"](body)
    text = f"def pyr_raw_response() -> bytes:\n    return {literal}\n\npyr_raw_response()\n"
    guests.append(Guest("headers", text, partial(headers["adapt"], path=path, headers=values)))
    for name, prefix in (("stream", "a4"), ("lookups", "a5"), ("lifetime", "a5")):
        lowerer = adapter(scripts, f"{prefix}-{name}")
        plan = lowerer["analyze"](source)
        transform = lowerer["adapt"]
        guests.append(Guest(name, lowerer["lower"](plan),
                            lambda ir, transform=transform, plan=plan: transform(ir, plan)))
    return guests


def tool(name, *args, phase=None):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    if "TMPDIR" in os.environ:
        env["TMPDIR"] = os.environ["TMPDIR"]
    result = subprocess.run(
        [f"/usr/bin/{name}", *args], env=env,
        capture_output=True, encoding="utf-8", errors="replace", check=False,
    )
    if result.returncode:
        detail = result.stderr.strip() or f"exit {result.returncode}"
        raise ValueError(f"{phase or 'build tool failed'} ({name}): {detail}")
    return result.stdout


def native(installation, directory, *args):
    result = run(installation, *args, cwd=directory)
    if result.returncode:
        detail = result.stderr.strip() or "Native service guest compilation failed"
        if re.search(r"^.+:\d+:\d+: (?:E\d{4}\b|SyntaxError:)", detail, re.MULTILINE):
            raise ValueError(f"generated service guest {directory.name}: {detail}")
        raise ValueError(detail)
    return result.stdout


def object_from_ir(path, text, optimization):
    path.write_text(text, encoding="utf-8")
    tool("opt-19", "-passes=verify", "-disable-output", path)
    obj = path.with_suffix(".o")
    tool("llc-19", f"-O{optimization}", "-relocation-model=pic", "-filetype=obj", path, "-o", obj)
    return obj


def compile_guest(installation, stage, guest, optimization):
    directory = stage / guest.name
    directory.mkdir()
    (directory / "verified-leaf.py").write_text(guest.source, encoding="utf-8")
    native(installation, directory, "build", "verified-leaf.py", "-O0", "-o", "leaf")
    objects = [object_from_ir(directory / "guest.ll", guest.adapt((directory / "leaf.ll").read_text()), optimization)]
    if guest.timer:
        (directory / "verified-timer.py").write_text(guest.timer, encoding="utf-8")
        text = native(installation, directory, "inspect", "verified-timer.py", "--emit=http-timer")
        objects.append(object_from_ir(directory / "timer.ll", text, optimization))
    return objects, sorted(directory.glob("leaf.*.o"))


def combine_support(support, candidate):
    previous = support.get(candidate.name)
    if previous is None:
        support[candidate.name] = candidate
    elif digest(previous) != digest(candidate):
        if candidate.name != "leaf.ref_list.o":
            raise ValueError(f"incompatible Native service helper {candidate.name}")
        def exports(path):
            return {line.split()[0] for line in tool("nm", "-g", "--defined-only", "--format=posix", path).splitlines()
                    if line.strip()}
        old, new = exports(previous), exports(candidate)
        if old < new:
            support[candidate.name] = candidate
        elif not new < old:
            raise ValueError("incompatible reference-list helpers")


def plan_general_service(root, module, symbol, concurrency, *, locked=None, postgresql=None, dotenv_disabled=False):
    from route_graph import DeclarationError, PARAMETER, service_analyzer
    from service_ir import compiler_input

    try:
        analyzer, graph = service_analyzer(root, module, symbol, locked=locked, postgresql=postgresql,
                                           dotenv_disabled=dotenv_disabled)
        for route in graph.routes:
            if any(("{" in segment or "}" in segment) and not PARAMETER.fullmatch(segment)
                   for segment in route.path.split("/")):
                raise DeclarationError(route.source, "Native route parameters must occupy a full path segment")
        plan = compiler_input(graph, analyzer, concurrency=concurrency)
    except DeclarationError as error:
        raise ServiceUnsupported(str(error)) from error
    inputs = analyzer.source_hashes
    if any(digest(path) != expected for path, expected in inputs.items()):
        raise ServiceUnsupported("service source changed during analysis")
    return GeneralServicePlan(json.dumps(plan, ensure_ascii=False).encode("utf-8"), inputs,
                              verified_tls=postgresql == "verified_tls")


def service_inputs(plan):
    return plan.inputs if isinstance(plan, GeneralServicePlan) else plan[2]


def plan_service(installation, entry, symbol):
    root = installation / "service"
    scripts = root / "scripts"
    original_source = None
    try:
        composed, sources, inputs = service_sources(entry, symbol)
        if composed:
            original_source = sources["app.py"]
            verify_composed(original_source, (root / "composed-shell.py").read_text(encoding="utf-8"))
            guests = composed_guests(scripts, sources["app.py"])
        else:
            guests = inventory_guests(scripts, sources)
    except ServiceUnsupported as error:
        raise ServiceUnsupported(error.located(entry, original_source)) from error
    except (TypeError, ValueError, IndexError, AttributeError, StopIteration) as error:
        detail = str(error) or "unsupported Native HTTP declaration"
        raise ServiceUnsupported(f"{entry}: {detail}") from error
    return composed, sources, inputs, guests


def compile_service(installation, plan, stage, executable, optimization):
    if isinstance(plan, GeneralServicePlan):
        engine = installation / "bin/pyrustc-native"
        result = subprocess.run(
            [engine, "emit-service", str(stage), f"-O{optimization}"],
            input=plan.wire, capture_output=True,
            env={"PATH": "/usr/bin:/bin", "LD_LIBRARY_PATH": str(installation / "lib"), "LC_ALL": "C"},
            cwd=stage, check=False,
        )
        if result.returncode:
            raise ServiceUnsupported(result.stderr.decode("utf-8", errors="replace").strip()
                                     or "could not lower Native routes")
        descriptor = stage / "host-profile"
        profile = descriptor.read_text(encoding="ascii") if descriptor.is_file() else "postgresql"
        archives = {"http": GENERAL_HTTP_HOST, "io": GENERAL_IO_HOST, "postgresql": GENERAL_SERVICE_HOST,
                    "http-client": GENERAL_HTTP_CLIENT_HOST}
        if profile not in archives:
            raise ServiceUnsupported("Native compiler emitted an invalid service host profile")
        if profile == "postgresql" and plan.verified_tls:
            host = installation / GENERAL_POSTGRESQL_TLS_HOST
            if not host.is_file():
                raise ServiceUnsupported("the installed PostgreSQL verified TLS host is missing")
        else:
            host = installation / archives[profile]
            if not host.is_file():
                if profile == "http-client":
                    raise ServiceUnsupported("the installed external HTTP host is missing")
                host = installation / GENERAL_SERVICE_HOST
        if executable:
            link = ("-Wl,--gc-sections",)
            if profile == "postgresql":
                files = json.loads((installation / "release.json").read_text(encoding="utf-8"))["files"]
                if POSTGRESQL_LINKER in files:
                    if any(not (installation / name).is_file() for name in POSTGRESQL_LINKER_FILES):
                        raise ServiceUnsupported("the installed PostgreSQL linker is incomplete")
                    linker_dir = (installation / POSTGRESQL_LINKER).parent
                    link = (f"-B{linker_dir}/", "-fuse-ld=lld",
                            "-Wl,--gc-sections,--rosegment,--icf=safe,-z,pack-relative-relocs")
            # Keep only math routines retained by the generated code and host.
            tool("cc", *link, *sorted(stage.glob("*.o")),
                 host, "-ldl", "-lpthread",
                 "-Wl,--push-state,-Bstatic", "-lm", "-Wl,--pop-state",
                 "-o", executable, phase="Native service link failed")
        if any(digest(path) != expected for path, expected in plan.inputs.items()):
            raise ServiceUnsupported("service source changed during compilation")
        return
    composed, sources, inputs, guests = plan
    root = installation / "service"
    scripts = root / "scripts"
    objects = []
    support = {}
    for guest in guests:
        generated, helpers = compile_guest(installation, stage, guest, optimization)
        objects.extend(generated)
        for helper in helpers:
            combine_support(support, helper)
    if composed:
        snapshot = stage / "application.py"
        snapshot.write_text(sources["app.py"], encoding="utf-8")
        linker = runpy.run_path(str(scripts / "link-v178-http-a5.py"))
        unsupported, _ = linker["unsupported_routes"](snapshot, stage)
        objects.append(unsupported)
    if executable:
        host = root / ("composed.a" if composed else "inventory.a")
        tool("cc", "-Wl,--gc-sections,--wrap=main", *objects,
             *(support[name] for name in sorted(support)), root / "entry.c", host,
             "-ldl", "-lpthread", "-lm", "-o", executable, phase="service link failed")
    if any(digest(path) != expected for path, expected in inputs.items()):
        raise ServiceUnsupported("service source changed during compilation")
