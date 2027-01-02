"""Static FastAPI declaration analysis used by the development inspector."""

import ast
import keyword
from dataclasses import dataclass, field, replace
from hashlib import sha256
from http import HTTPStatus
from pathlib import PurePosixPath
from io import BytesIO
import re
import symtable
import sys
import tokenize
from urllib.parse import quote, unquote

from http_parameters import HTTP_SOURCES, HttpOptions, compile_http_plan
from httpx_compat import MODULE as NATIVE_HTTP_MODULE, OPERATIONS as HTTP_OPERATIONS, PREFIX as HTTP_PREFIX, lower as lower_httpx
from json_body import BodyOptions, compile_json_plan
from lockfile import MODULE, LockedSources
from model_schema import (
    ABSENT, NATIVE_SCALARS, DeclarationError, DefaultValue, FieldDeclaration, Location, ModelSchema, Symbol, TypeRef,
    element_type, field_default, make_field, native_default, read_field_declaration, static_literal, union_type,
)
from product import syntax_diagnostic


METHODS = frozenset({"get", "post", "put", "patch", "delete"})
EXTERNAL_MODULES = frozenset({"asyncio", "base64", "collections", "collections.abc", "contextlib", "fastapi",
                              "fastapi.status", "fastapi.middleware", "fastapi.middleware.cors", "fastapi.responses",
                              "fastapi.exceptions", "starlette", "starlette.middleware", "starlette.middleware.cors",
                              "starlette.responses", "starlette.exceptions", "os", "pathlib", "pydantic",
                              "pyrustc_io", "pyrustc_pg", NATIVE_HTTP_MODULE, "typing"})
# Top-level import roots owned by wheels in the pinned FastAPI reference environment.
LOCKED_FASTAPI_IMPORT_ROOTS = frozenset({
    "annotated_doc", "annotated_types", "anyio", "click", "fastapi", "h11", "idna",
    "opentelemetry", "pydantic", "pydantic_core", "starlette", "typing_extensions",
    "typing_inspection", "uvicorn",
})
# Names present in only one of the Debian 3.11 build and CPython 3.14 reference inventories.
STDLIB_VERSION_ROOTS = frozenset({
    "_android_support", "_apple_support", "_ast_unparse", "_bootsubprocess", "_colorize",
    "_compression", "_crypt", "_hmac", "_interpchannels", "_interpqueues", "_interpreters",
    "_ios_support", "_msi", "_opcode_metadata", "_py_warnings", "_pydatetime", "_pylong",
    "_pyrepl", "_remote_debugging", "_sha2", "_sha256", "_sha512", "_suggestions",
    "_sysconfig", "_types", "_wmi", "_zstd", "aifc", "annotationlib", "asynchat", "asyncore",
    "audioop", "cgi", "cgitb", "chunk", "compression", "crypt", "distutils", "imghdr", "imp",
    "lib2to3", "mailcap", "msilib", "nis", "nntplib", "ossaudiodev", "pipes", "smtpd", "sndhdr",
    "spwd", "sunau", "telnetlib", "uu", "xdrlib",
})
RESERVED_NAMESPACE_ROOTS = (
    EXTERNAL_MODULES | LOCKED_FASTAPI_IMPORT_ROOTS | STDLIB_VERSION_ROOTS | sys.stdlib_module_names
)
HTTP_STATUS = {f"{status.value}_{status.name}": status.value for status in HTTPStatus}
BINDERS = {
    f"fastapi.{name}": name.lower() for name in ("Path", "Query", "Header", "Cookie", "Body", "Depends")
}
POSTGRES_COMPAT_OPERATIONS = frozenset({
    "open_literal", "fetch_rows", "fetch_row", "row_count", "row_int", "row_text", "drop_rows", "execute_schema",
    "fetchval_int", "fetchval_bool", "fetchval_text",
})
EXTERNAL_MEMBERS = {
    "asyncio": frozenset({"sleep"}),
    "collections": frozenset({"abc"}),
    "collections.abc": frozenset({"AsyncGenerator", "AsyncIterator", "Generator", "Iterator"}),
    "base64": frozenset({"b64encode"}),
    "contextlib": frozenset({"AbstractAsyncContextManager", "asynccontextmanager"}),
    "fastapi": frozenset({"APIRouter", "FastAPI", "HTTPException", "Request", "Response", "status", "middleware", "responses", "exceptions"}
                         | {name.removeprefix("fastapi.") for name in BINDERS}),
    "os": frozenset({"getenv", "environ"}),
    "dotenv": frozenset({"load_dotenv"}),
    "os.environ": frozenset({"get"}),
    "pathlib": frozenset({"Path", "PosixPath", "PurePath", "PurePosixPath"}),
    "pydantic": frozenset({"BaseModel", "ConfigDict", "Field", "create_model"}),
    "pyrustc_io": frozenset({"sleep", "tcp_exchange"}),
    NATIVE_HTTP_MODULE: HTTP_OPERATIONS,
    "pyrustc_pg": frozenset({
        "open_pool", "close_pool", "acquire", "release", "begin", "commit", "rollback", "execute",
        "fetch_int", "fetch_bool", "fetch_text", "fetch_bytes", "fetch_is_null",
    }) | POSTGRES_COMPAT_OPERATIONS,
    "typing": frozenset({"Annotated", "Any", "AsyncContextManager", "AsyncGenerator", "AsyncIterator", "Callable", "ClassVar",
                        "Dict", "Generator", "Iterator", "List", "Literal", "Mapping", "Optional",
                        "Sequence", "Tuple", "Type", "TypeAlias", "Union", "cast"}),
    "fastapi.status": frozenset(f"HTTP_{name}" for name in HTTP_STATUS),
    "fastapi.middleware": frozenset({"cors"}),
    "fastapi.middleware.cors": frozenset({"CORSMiddleware"}),
    "fastapi.responses": frozenset({"Response", "JSONResponse", "PlainTextResponse"}),
    "fastapi.exceptions": frozenset({"HTTPException", "RequestValidationError"}),
    "starlette": frozenset({"middleware", "responses", "exceptions"}),
    "starlette.middleware": frozenset({"cors"}),
    "starlette.middleware.cors": frozenset({"CORSMiddleware"}),
    "starlette.responses": frozenset({"Response", "JSONResponse", "PlainTextResponse"}),
    "starlette.exceptions": frozenset({"HTTPException"}),
}
TYPING_ALIASES = {
    "typing.AsyncContextManager": "contextlib.AbstractAsyncContextManager",
    "typing.Type": "type",
    "starlette.middleware.cors.CORSMiddleware": "fastapi.middleware.cors.CORSMiddleware",
    "starlette.responses.Response": "fastapi.Response",
    "fastapi.responses.Response": "fastapi.Response",
    "fastapi.exceptions.HTTPException": "fastapi.HTTPException",
    "starlette.responses.JSONResponse": "fastapi.responses.JSONResponse",
    "starlette.responses.PlainTextResponse": "fastapi.responses.PlainTextResponse",
}
ROUTE_METADATA = frozenset({
    "tags", "name", "summary", "description", "response_description", "operation_id",
    "deprecated", "include_in_schema",
})
ROUTE_OPTIONS = ROUTE_METADATA | {"path", "dependencies", "status_code", "response_model", "response_model_by_alias"}
PARAMETER = re.compile(r"\{([A-Za-z_][A-Za-z_0-9]*)(?::([^{}]+))?\}")
CONVERTERS = {"str": "[^/]+", "int": "[0-9]+"}
MISSING = object()
UNINITIALIZED = object()
OPAQUE = object()


@dataclass(frozen=True)
class Binding:
    kind: str
    source: Location
    expression: str
    target: Symbol | None = None
    use_cache: bool = True
    http: HttpOptions | None = None
    from_annotation: bool = False
    body: BodyOptions | None = None
    scope: str | None = None


@dataclass(frozen=True)
class Parameter:
    name: str
    kind: str
    annotation: str | None
    default: str | None
    binding: Binding | None
    source: Location
    type_ref: TypeRef | None = None
    literal_default: DefaultValue | None = None
    default_at: Location | None = None
    required_default: bool = False


@dataclass(frozen=True)
class Route:
    method: str
    path: str
    endpoint: Symbol
    asynchronous: bool
    parameters: tuple[Parameter, ...]
    dependencies: tuple[Binding, ...]
    response_model: str | None
    return_annotation: str | None
    status_code: int | None
    source: Location
    inclusions: tuple[Location, ...] = ()
    response_type: TypeRef | None = None
    return_type: TypeRef | None = None
    response_by_alias: bool = True

    def http_plan(self):
        return compile_http_plan(self, compile_path(self.path)[1])

    def json_plan(self, models):
        return compile_json_plan(self, compile_path(self.path)[1], models)


@dataclass(frozen=True)
class FrameworkRoute:
    path: str
    purpose: str
    methods: tuple[str, ...] = ("GET", "HEAD")


@dataclass(frozen=True)
class Match:
    status: int | None
    route: Route | None = None
    parameters: dict = field(default_factory=dict)
    allow: str | None = None
    location: str | None = None
    framework_route: FrameworkRoute | None = None


def compile_path(path):
    parts = []
    converters = {}
    start = 0
    for match in PARAMETER.finditer(path):
        literal = path[start:match.start()]
        name, converter = match.groups()
        converter = converter or "str"
        if "{" in literal or "}" in literal or converter not in CONVERTERS or name in converters:
            raise ValueError(f"unsupported parameter declaration in path {path!r}")
        parts.extend((re.escape(literal), f"(?P<{name}>{CONVERTERS[converter]})"))
        converters[name] = converter
        start = match.end()
    remainder = path[start:]
    if "{" in remainder or "}" in remainder:
        raise ValueError(f"invalid parameter declaration in path {path!r}")
    parts.append(re.escape(remainder))
    return re.compile("^" + "".join(parts) + "$"), converters


@dataclass(frozen=True)
class RouteGraph:
    entry: str
    sources: tuple[str, ...]
    routes: tuple[Route, ...]
    root_path: str
    redirect_slashes: bool
    framework_routes: tuple[FrameworkRoute, ...] = ()
    models: tuple[ModelSchema, ...] = ()
    middleware: tuple[dict, ...] = ()
    exception_handlers: tuple[dict, ...] = ()

    def match(self, method, target, *, server_root_path=""):
        """Match a request against the framework reservations and initial application routes."""
        raw_path, separator, query = target.partition("?")
        if not raw_path.startswith("/"):
            raise ValueError("expected an origin-form request target")
        path = server_root_path + unquote(raw_path)
        root = self.root_path or server_root_path

        def route_path(full_path):
            if root and (full_path == root or full_path.startswith(root + "/")):
                return full_path[len(root):]
            return full_path

        patterns = [(route, *compile_path(route.path)) for route in (*self.framework_routes, *self.routes)]
        matched_path = route_path(path)
        partial = None
        for route, pattern, converters in patterns:
            matched = pattern.match(matched_path)
            if matched is None:
                continue
            if isinstance(route, FrameworkRoute):
                if method in route.methods:
                    return Match(None, framework_route=route)
            elif method == route.method:
                parameters = {
                    name: int(value) if converters[name] == "int" else value
                    for name, value in matched.groupdict().items()
                }
                return Match(None, route, parameters)
            if partial is None:
                partial = route
        if partial is not None:
            if isinstance(partial, FrameworkRoute):
                return Match(405, allow=", ".join(partial.methods), framework_route=partial)
            return Match(405, partial, allow=partial.method)
        if self.redirect_slashes and matched_path != "/":
            alternate = path.rstrip("/") if matched_path.endswith("/") else path + "/"
            if any(pattern.match(route_path(alternate)) for _, pattern, _ in patterns):
                return Match(307, location=quote(alternate + separator + query, safe=":/%#?=@[]!$&'()*+,;"))
        return Match(404)


@dataclass(frozen=True)
class External:
    name: str


@dataclass(frozen=True)
class StartupEnvironment:
    key: str
    default: str | None
    required: bool = False
    conversion: str = "text"

    @property
    def type_ref(self):
        if self.conversion == "int":
            return TypeRef("i64")
        if self.conversion == "bool":
            return TypeRef("bool")
        if self.required or self.default is not None:
            return TypeRef("str")
        return TypeRef("optional", (TypeRef("str"),))


@dataclass(frozen=True)
class TypeHint:
    text: str
    type_ref: TypeRef
    binding: Binding | None = None
    fields: tuple[FieldDeclaration, ...] = ()


@dataclass
class Scope:
    file: str
    module: str
    package: str
    namespace: str
    outer: "Scope | None" = None
    locals: frozenset[str] = frozenset()
    names: dict = field(default_factory=dict)
    lines: tuple[str, ...] = ()
    initializers: dict[str, ast.expr] = field(default_factory=dict)
    storage: dict[str, Symbol] = field(default_factory=dict)
    symbol_table: symtable.SymbolTable | None = None

    def location(self, node):
        line, offset = getattr(node, "lineno", 1), getattr(node, "col_offset", 0)
        if line <= len(self.lines):
            offset = len(self.lines[line - 1].encode("utf-8")[:offset].decode("utf-8"))
        return Location(self.file, line, offset + 1)

    def fail(self, node, message):
        raise DeclarationError(self.location(node), message)

    def lookup(self, name):
        if name in self.names:
            return self.names[name]
        if name in self.locals:
            return UNINITIALIZED
        if self.outer is not None:
            return self.outer.lookup(name)
        return MISSING

    def bind(self, name, value, node):
        if name in self.names:
            if self.names[name] is value and isinstance(value, LocalModule):
                return
            self.fail(node, f"ambiguous or rebound declaration {name!r}")
        self.names[name] = value

    def symbol(self, name, node):
        return Symbol(f"{self.module}:{self.namespace}{name}", self.location(node))


@dataclass(frozen=True)
class Function:
    node: ast.FunctionDef | ast.AsyncFunctionDef
    scope: Scope
    symbol: Symbol
    parameters: tuple[Parameter, ...]
    returns: TypeHint | None
    async_context_manager: bool = False
    application_parameter: str | None = None


@dataclass
class LocalModule:
    scope: Scope
    is_package: bool
    loading: bool = True


@dataclass(frozen=True)
class StateSource:
    symbol: Symbol
    expression: ast.expr
    scope: Scope
    application: Symbol | None = None
    startup: bool = False


@dataclass(frozen=True)
class StateMember:
    symbol: Symbol
    storage: Symbol
    annotation: TypeRef | None


@dataclass
class Router:
    is_app: bool
    prefix: str
    root_path: str
    redirect_slashes: bool
    dependencies: tuple[Binding, ...]
    framework_routes: tuple[FrameworkRoute, ...] = ()
    entries: list = field(default_factory=list)
    state: dict[str, StateMember] = field(default_factory=dict)
    instance: Symbol | None = None
    lifespan: Symbol | None = None
    middleware: list[dict] = field(default_factory=list)
    exception_handlers: list[dict] = field(default_factory=list)


@dataclass(frozen=True)
class Inclusion:
    router: Router
    prefix: str
    dependencies: tuple[Binding, ...]
    source: Location


def contains_router(router, target):
    pending, seen = [router], set()
    while pending:
        current = pending.pop()
        if current is target:
            return True
        if id(current) not in seen:
            seen.add(id(current))
            pending.extend(entry.router for entry in current.entries if isinstance(entry, Inclusion))
    return False


def function_body_nodes(function):
    pending = list(reversed(function.body))
    while pending:
        node = pending.pop()
        yield node
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda, ast.ClassDef)):
            pending.extend(reversed(list(ast.iter_child_nodes(node))))


def yield_sites(function):
    return (node for node in function_body_nodes(function) if isinstance(node, (ast.Yield, ast.YieldFrom)))


def ident(value, scope, node):
    if isinstance(value, External):
        return value.name
    if isinstance(value, (Function, ModelSchema)):
        return value.symbol.name
    if isinstance(value, TypeHint):
        return value.text
    if value is None or type(value) in {str, int, float, bool}:
        return repr(value)
    scope.fail(node, "expected a statically resolved type or symbol")


def literal(node, expected, scope):
    if not isinstance(node, ast.Constant) or type(node.value) is not expected:
        scope.fail(node, f"expected a literal {expected.__name__}")
    return node.value


def options(call, supported, scope):
    result = {}
    for keyword in call.keywords:
        if keyword.arg not in supported or keyword.arg in result:
            scope.fail(keyword, f"unsupported or repeated declaration option {keyword.arg or '**'}")
        result[keyword.arg] = keyword.value
    return result


def required_argument(call, keywords, name, scope):
    keyword = keywords.pop(name, None)
    if len(call.args) == 1 and keyword is None:
        return call.args[0]
    if not call.args and keyword is not None:
        return keyword
    scope.fail(call, f"expected exactly one {name!r} argument")


def is_passive(node):
    return (isinstance(node, ast.Pass) or
            isinstance(node, ast.Expr) and isinstance(node.value, ast.Constant) and isinstance(node.value.value, str))


def module_files(stem):
    for suffix in (".py", ".pyc"):
        for path in (stem.with_suffix(suffix), stem / f"__init__{suffix}"):
            if path.is_file():
                yield path
    for paths in (stem.parent.glob(f"{stem.name}.*"), stem.glob("__init__.*")):
        for path in sorted(paths):
            if path.suffix in {".so", ".pyd"} and path.is_file():
                yield path


class Analyzer:
    def __init__(self, root, locked=None, compatibility=None, *, dotenv_disabled=False):
        self.compatibility = compatibility
        self.dotenv_disabled = dotenv_disabled
        self.uses_disabled_dotenv = False
        self.root = root.resolve()
        self.locked = locked if locked is not None else LockedSources()
        self.locked_imports = {name.split(".", 1)[0] for name in self.locked.native_modules}
        self.modules = {}
        self.local_paths = set()
        self.source_text = {}
        self.source_hashes = {}
        self.factories = set()
        self.factory_instances = {}
        self.flat_import_styles = {}
        self.models = {}
        self.model_names = {}
        self.functions = {}
        self.state_sources = {}
        self.middleware_collections = set()
        self.httpx_modules = set()
        self.startup_reads = set()
        self.state_annotations = []
        self.selected_app = None

    def module_path(self, name):
        path = self.root.joinpath(*name.split("."))
        package = path / "__init__.py"
        if package.is_file():
            return package
        module = path.with_suffix(".py")
        if module.is_file():
            return module
        # A project-local namespace portion has no initializer to analyze.
        external_root = "." not in name and name in RESERVED_NAMESPACE_ROOTS
        return path if path.is_dir() and not external_root else None

    def reject_dependency_shadow(self, name, scope, node, *, owner=None):
        for directory in sorted(self.locked.native_roots):
            if directory == owner:
                continue
            stem = directory / name
            shadow = next(module_files(stem), None)
            if shadow is None and stem.is_dir():
                shadow = stem
            if shadow is not None:
                scope.fail(node, f"import root {name!r} conflicts with dependency source "
                                 f"{shadow.relative_to(self.root).as_posix()!r}")

    def import_path(self, name, scope, node):
        root = name.split(".", 1)[0]
        origin = self.locked.native_modules.get(scope.module)
        target = self.locked.native_modules.get(name)
        if root in self.locked_imports:
            if (root in RESERVED_NAMESPACE_ROOTS or self.module_path(root) is not None
                    or next(module_files(self.root / root), None) is not None):
                scope.fail(node, f"locked import root {root!r} conflicts with a project or external module")
            top = self.locked.native_modules[root].path
            owner = top.parent.parent if top.name == "__init__.py" else top.parent
            self.reject_dependency_shadow(root, scope, node, owner=owner)
            if target is None:
                scope.fail(node, f"Native module {name!r} is missing from the dependency lock")
            if origin and target.package != origin.package and target.package not in origin.requires:
                scope.fail(node, f"locked package {origin.package!r} does not declare dependency {target.package!r}")
            path = target.path
            stem = path.parent if path.name == "__init__.py" else path.with_suffix("")
            if path.resolve() != path or any(candidate != path for candidate in module_files(stem)):
                scope.fail(node, f"ambiguous source or unsupported extension for locked module {name!r}")
            return path
        path = self.module_path(name)
        if path is not None and origin:
            scope.fail(node, f"locked package {origin.package!r} cannot import unpinned project module {name!r}")
        if path is not None and any(path.resolve().is_relative_to(root) for root in self.locked.native_roots):
            scope.fail(node, f"dependency source {name!r} must be imported by its locked module name")
        if path is not None:
            self.reject_dependency_shadow(root, scope, node)
        return path

    def load(self, name, scope, node):
        path = self.import_path(name, scope, node)
        if name in self.modules:
            module = self.modules[name]
            if module.loading:
                scope.fail(node, f"cyclic import of {name!r}")
            return module
        parent_name, _, member = name.rpartition(".")
        parent = None
        if parent_name:
            parent = self.modules.get(parent_name) or self.load(parent_name, scope, node)
            if not parent.is_package:
                scope.fail(node, f"{parent_name!r} is not a package")
            if name in self.modules:
                return self.load(name, scope, node)
        if path is None:
            scope.fail(node, f"cannot resolve local module {name!r}")
        is_namespace = path.is_dir()
        is_package = is_namespace or path.name == "__init__.py"
        path = path.resolve()
        if not path.is_relative_to(self.root) or path in self.local_paths:
            scope.fail(node, f"ambiguous or out-of-project module {name!r}")
        child = Scope(path.relative_to(self.root).as_posix(), name, name if is_package else parent_name, "")
        module = LocalModule(child, is_package)
        self.modules[name] = module
        self.local_paths.add(path)
        if not is_namespace:
            try:
                self.read_module(path, child)
            except DeclarationError as error:
                if node is not None:
                    error.import_trace.append(f"  imported {name!r} at {scope.location(node)}")
                raise
        module.loading = False
        if parent is not None:
            if parent.scope.lookup(member) is not MISSING:
                scope.fail(node, f"ambiguous package member {name!r}")
            parent.scope.names[member] = module
        return module

    def read_module(self, path, child):
        data = path.read_bytes()
        fingerprint = sha256(data).hexdigest()
        locked = self.locked.native_modules.get(child.module)
        if locked is not None and fingerprint != locked.sha256:
            child.fail(None, "source changed after dependency lock verification")
        try:
            tree = ast.parse(data, filename=child.file)
            # The Python compiler also checks symbol rules such as duplicate parameters.
            compile(tree, child.file, "exec", dont_inherit=True)
            if NATIVE_HTTP_MODULE.encode() in data:
                for node in ast.walk(tree):
                    if (isinstance(node, ast.ImportFrom) and node.module == NATIVE_HTTP_MODULE
                            or isinstance(node, ast.Import) and any(alias.name == NATIVE_HTTP_MODULE for alias in node.names)):
                        child.fail(node, "Native HTTP operations require static HTTPX lowering")
            encoding, _ = tokenize.detect_encoding(BytesIO(data).readline)
            source = data.decode(encoding).replace("\r\n", "\n").replace("\r", "\n")
            if self.compatibility is not None:
                source = self.compatibility.read(child.module, child.file, tree, source)
                tree = ast.parse(source, filename=child.file)
            if "httpx" in source and self.module_path("httpx") is None and "httpx" not in self.locked_imports:
                source, lowered = lower_httpx(child.file, tree, source,
                                             system_os=self.module_path("os") is None and "os" not in self.locked_imports)
                if lowered:
                    self.reject_dependency_shadow("httpx", child, tree.body[0])
                    if self.module_path(NATIVE_HTTP_MODULE) is not None or NATIVE_HTTP_MODULE in self.locked_imports:
                        child.fail(tree.body[0], "project dependency conflicts with Native HTTP operations")
                    self.reject_dependency_shadow(NATIVE_HTTP_MODULE, child, tree.body[0])
                    self.httpx_modules.add(child.module)
                    tree = ast.parse(source, filename=child.file)
            self.source_text[child.file] = source
            self.source_hashes[path] = fingerprint
            child.lines = tuple(source.split("\n"))
        except SyntaxError as error:
            raise syntax_diagnostic(error) from error
        self.statements(tree.body, child)

    def imported(self, name, scope, node):
        root = name.split(".", 1)[0]
        if root == NATIVE_HTTP_MODULE and scope.module not in self.httpx_modules:
            scope.fail(node, "Native HTTP operations require static HTTPX lowering")
        if root in self.locked_imports or self.module_path(root) is not None:
            if name == root and not scope.package:
                self.flat_import(name, relative=False, scope=scope, node=node)
            return self.load(name, scope, node)
        if root in RESERVED_NAMESPACE_ROOTS:
            self.reject_dependency_shadow(root, scope, node)
        if name == "dotenv" and self.dotenv_disabled:
            self.reject_dependency_shadow(root, scope, node)
            return External(name)
        if name in EXTERNAL_MODULES:
            return External(name)
        scope.fail(node, f"unsupported or unresolved import {name!r}")

    def flat_import(self, name, *, relative, scope, node):
        if self.flat_import_styles.setdefault(name, relative) != relative:
            scope.fail(node, f"ambiguous absolute and project-relative imports of {name!r}")

    def member(self, base, name, scope, node):
        if isinstance(base, External):
            if base.name == NATIVE_HTTP_MODULE and (
                    scope.module not in self.httpx_modules or not isinstance(node, ast.alias)
                    or node.asname != HTTP_PREFIX + name):
                scope.fail(node, "Native HTTP operations require static HTTPX lowering")
            if base.name == "pyrustc_pg" and name in POSTGRES_COMPAT_OPERATIONS:
                if (self.compatibility is None or not isinstance(node, ast.alias)
                        or node.asname != f"__pyr_pg_{name}"):
                    scope.fail(node, f"PostgreSQL compatibility operation {name!r} requires static asyncpg lowering")
            if name in EXTERNAL_MEMBERS.get(base.name, ()):
                qualified = f"{base.name}.{name}"
                return External(TYPING_ALIASES.get(qualified, qualified))
            scope.fail(node, f"unsupported framework or typing symbol {base.name}.{name}")
        if isinstance(base, LocalModule):
            value = base.scope.lookup(name)
            if value is not MISSING:
                return value
        if isinstance(base, PurePosixPath):
            if name in {"name", "parent"}:
                return getattr(base, name)
            if name in {"stem", "suffix"}:
                # The locked CPython reference treats a trailing dot as a suffix.
                suffix = "." + base.name.rsplit(".", 1)[-1] if "." in base.name.lstrip(".") else ""
                return suffix if name == "suffix" else base.name.removesuffix(suffix)
            scope.fail(node, f"unsupported pure path member {name!r}")
        scope.fail(node, f"cannot resolve static member {name!r}")

    def imports(self, node, scope):
        if isinstance(node, ast.Import):
            for alias in node.names:
                value = self.imported(alias.name, scope, alias)
                name = alias.name.split(".", 1)[0]
                if not alias.asname and alias.name != name:
                    value = self.modules.get(name) if isinstance(value, LocalModule) else External(name)
                scope.bind(alias.asname or name, value, alias)
            return
        name = node.module or ""
        if node.level:
            parts = scope.package.split(".") if scope.package else []
            if node.level == 1 and not scope.package and name and "." not in name:
                self.flat_import(name, relative=True, scope=scope, node=node)
                base = self.load(name, scope, node)
                self.from_members(base, name, node, scope)
                return
            if len(parts) < node.level:
                scope.fail(node, "relative import is outside the project package")
            name = ".".join(parts[:len(parts) - node.level + 1] + ([name] if name else []))
        base = self.modules.get(name)
        # A package initializer can import its own submodules while loading.
        if base is None or not (base.loading and base.is_package and node.level and not node.module):
            base = self.imported(name, scope, node)
        self.from_members(base, name, node, scope)

    def from_members(self, base, name, node, scope):
        for alias in node.names:
            if alias.name == "*":
                scope.fail(alias, "ambiguous wildcard import")
            if isinstance(base, LocalModule) and base.is_package and base.scope.lookup(alias.name) is MISSING:
                value = self.load(f"{name}.{alias.name}", scope, alias)
            else:
                value = self.member(base, alias.name, scope, alias)
            local = alias.asname or alias.name
            scope.bind(local, value, alias)
            if isinstance(base, LocalModule) and alias.name in base.scope.storage:
                scope.storage[local] = base.scope.storage[alias.name]

    def storage_origin(self, node, scope):
        if isinstance(node, ast.Name):
            while scope is not None:
                if node.id in scope.names or node.id in scope.locals:
                    return scope.storage.get(node.id)
                scope = scope.outer
        elif isinstance(node, ast.Attribute):
            try:
                module = self.reference(node.value, scope)
            except DeclarationError:
                return None
            if isinstance(module, LocalModule):
                return module.scope.storage.get(node.attr)
        return None

    def reference(self, node, scope):
        if isinstance(node, ast.Name):
            result = scope.lookup(node.id)
            if result is UNINITIALIZED:
                scope.fail(node, f"local declaration {node.id!r} is used before initialization")
            if result is not MISSING:
                return result
            if node.id in {"bool", "bytes", "dict", "float", "int", "list", "object", "set", "str", "tuple", "type", "Exception"}:
                return External(node.id)
            scope.fail(node, f"unresolved declaration {node.id!r}")
        if isinstance(node, ast.Attribute):
            return self.member(self.reference(node.value, scope), node.attr, scope, node)
        scope.fail(node, "expected a statically named declaration")

    def binding(self, node, scope):
        if not isinstance(node, ast.Call):
            return None
        value = self.reference(node.func, scope)
        kind = BINDERS.get(value.name) if isinstance(value, External) else None
        if kind is None:
            return None
        if kind in HTTP_SOURCES or kind == "body":
            settings = {"strict": False, "allow_inf_nan": None}
            if kind == "header":
                settings["convert_underscores"] = True
            if kind == "body":
                settings["embed"] = False
            extra = {*settings, "media_type"} if kind == "body" else settings
            declaration = read_field_declaration(node, scope.location, extra_options=extra)
            for keyword in node.keywords:
                if keyword.arg in settings and not (isinstance(keyword.value, ast.Constant)
                                                    and keyword.value.value is None):
                    settings[keyword.arg] = literal(keyword.value, bool, scope)
                elif kind == "body" and keyword.arg == "media_type":
                    literal(keyword.value, str, scope)
            if kind == "body":
                return Binding(kind, scope.location(node), ast.unparse(node), body=BodyOptions(declaration, **settings))
            return Binding(kind, scope.location(node), ast.unparse(node), http=HttpOptions(declaration, **settings))
        symbol, cache, dependency_scope = None, True, None
        if kind == "depends":
            keywords = options(node, {"dependency", "use_cache", "scope"}, scope)
            target = required_argument(node, keywords, "dependency", scope)
            function = self.reference(target, scope)
            if not isinstance(function, Function):
                scope.fail(target or node, "Depends target must be a project function")
            symbol = function.symbol
            if "use_cache" in keywords:
                cache = literal(keywords["use_cache"], bool, scope)
            if "scope" in keywords and not (
                isinstance(keywords["scope"], ast.Constant) and keywords["scope"].value is None
            ):
                declared_scope = keywords["scope"]
                dependency_scope = literal(declared_scope, str, scope)
                if dependency_scope not in {"function", "request"}:
                    scope.fail(declared_scope, "yield dependency scope must be 'function' or 'request'")
                if function.async_context_manager or not any(yield_sites(function.node)):
                    scope.fail(declared_scope, "explicit dependency scope requires a yield function")
        return Binding(kind, scope.location(node), ast.unparse(node), symbol, cache, scope=dependency_scope)

    def dependency_list(self, node, scope):
        if isinstance(node, ast.Constant) and node.value is None:
            return ()
        if not isinstance(node, (ast.List, ast.Tuple)):
            scope.fail(node, "expected a literal sequence of Depends declarations")
        result = tuple(self.binding(entry, scope) for entry in node.elts)
        if any(binding is None or binding.kind != "depends" for binding in result):
            scope.fail(node, "expected a literal sequence of Depends declarations")
        return result

    def hint(self, node, scope):
        if isinstance(node, ast.Subscript):
            base = self.reference(node.value, scope)
            name = ident(base, scope, node.value)
            arguments = node.slice.elts if isinstance(node.slice, ast.Tuple) else [node.slice]
            if base == External("typing.Annotated"):
                if len(arguments) < 2:
                    scope.fail(node, "Annotated requires a type and metadata")
                hint = self.hint(arguments[0], scope)
                binding = hint.binding
                fields = list(hint.fields)
                for metadata in arguments[1:]:
                    declaration = self.field_declaration(metadata, scope)
                    if declaration is not None:
                        fields.append(declaration)
                        continue
                    current = self.binding(metadata, scope)
                    if current is not None:
                        binding = replace(current, from_annotation=True)
                    else:
                        value = self.value(metadata, scope)
                        if value is not None and type(value) not in {str, int, float, bool}:
                            scope.fail(metadata, "unsupported Annotated metadata")
                text = f"{name}[{hint.text}, {', '.join(map(ast.unparse, arguments[1:]))}]"
                return TypeHint(text, hint.type_ref, binding, tuple(fields))
            if base == External("typing.Callable") and len(arguments) == 2 and isinstance(arguments[0], ast.List):
                inputs = [self.hint(arg, scope) for arg in arguments[0].elts]
                output = self.hint(arguments[1], scope)
                params = (*inputs, output)
                text = f"{name}[[{', '.join(param.text for param in inputs)}], {output.text}]"
                return TypeHint(text, TypeRef("generic", tuple(param.type_ref for param in params), name=name))
            if base == External("contextlib.AbstractAsyncContextManager") and len(arguments) not in {1, 2}:
                scope.fail(node, "AsyncContextManager requires one or two type arguments")
            params = [self.hint(arg, scope) for arg in arguments]
            types = tuple(element_type(param.type_ref, param.fields) for param in params)
            if base in (External("list"), External("typing.List"), External("typing.Optional"),
                        External("type")) and len(types) != 1:
                scope.fail(node, f"{name} requires one type argument")
            if base in (External("list"), External("typing.List")):
                type_ref = TypeRef("list", types)
            elif base == External("typing.Optional"):
                type_ref = union_type((*types, TypeRef("none")))
            elif base == External("typing.Union") and types:
                type_ref = union_type(types)
            else:
                type_ref = TypeRef("generic", types, name=name)
            return TypeHint(f"{name}[{', '.join(param.text for param in params)}]", type_ref)
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
            left, right = self.hint(node.left, scope), self.hint(node.right, scope)
            types = tuple(element_type(hint.type_ref, hint.fields) for hint in (left, right))
            return TypeHint(f"{left.text} | {right.text}", union_type(types))
        value = node.value if isinstance(node, ast.Constant) else self.reference(node, scope)
        if isinstance(value, TypeHint):
            return value
        name = ident(value, scope, node)
        if isinstance(value, ModelSchema):
            type_ref = TypeRef("model", declaration=value.symbol)
        elif value == External("bytes"):
            type_ref = TypeRef("bytes")
        elif isinstance(value, External) and value.name in NATIVE_SCALARS:
            type_ref = TypeRef(NATIVE_SCALARS[value.name])
        elif value is None:
            type_ref = TypeRef("none")
        else:
            type_ref = TypeRef("named", name=name)
        return TypeHint(name, type_ref)

    def field_declaration(self, node, scope):
        if isinstance(node, ast.Call) and self.reference(node.func, scope) == External("pydantic.Field"):
            return read_field_declaration(node, scope.location)
        if isinstance(node, (ast.Name, ast.Attribute)):
            value = self.reference(node, scope)
            if isinstance(value, FieldDeclaration):
                return value
        return None

    def configuration(self, node, scope, *, allow_startup=False):
        if isinstance(node, ast.Subscript) and isinstance(node.value, (ast.Name, ast.Attribute)):
            if self.reference(node.value, scope) == External("os.environ"):
                return self.environment(node, node.slice, None, scope, allow_startup, required=True)
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Div):
            path = self.value(node.left, scope)
            if isinstance(path, PurePosixPath):
                return path / self.path_part(node.right, scope)
        if isinstance(node, ast.Attribute):
            base = self.value(node.value, scope)
            if isinstance(base, PurePosixPath):
                return self.member(base, node.attr, scope, node)
        if not isinstance(node, ast.Call):
            return MISSING
        if isinstance(node.func, ast.Attribute):
            base = self.value(node.func.value, scope)
            if isinstance(base, PurePosixPath):
                if not node.keywords and node.func.attr == "joinpath":
                    return base.joinpath(*(self.path_part(arg, scope) for arg in node.args))
                if not node.args and not node.keywords and node.func.attr == "as_posix":
                    return base.as_posix()
                scope.fail(node, f"unsupported pure path operation {node.func.attr!r}")
            function = self.member(base, node.func.attr, scope, node.func)
        elif isinstance(node.func, ast.Name):
            function = self.reference(node.func, scope)
        else:
            return MISSING
        if function in (External("os.getenv"), External("os.environ.get")):
            keywords = options(node, {"key", "default"}, scope)
            if len(node.args) > 2:
                scope.fail(node, "startup environment access requires a key and optional default")
            for name, argument in zip(("key", "default"), node.args):
                if name in keywords:
                    scope.fail(argument, f"repeated startup environment {name} argument")
                keywords[name] = argument
            if "key" not in keywords:
                scope.fail(node, "startup environment access requires a key")
            return self.environment(node, keywords["key"], keywords.get("default"), scope, allow_startup)
        if function in (External("pathlib.Path"), External("pathlib.PosixPath"),
                        External("pathlib.PurePath"), External("pathlib.PurePosixPath")):
            if node.keywords:
                scope.fail(node, "pure path construction requires positional arguments")
            return PurePosixPath(*(self.path_part(arg, scope) for arg in node.args))
        if function in (External("str"), External("int"), External("bool")):
            if len(node.args) == 1 and not node.keywords:
                operand = node.args[0]
                value = self.value(operand, scope, allow_startup=allow_startup)
                if isinstance(value, PurePosixPath) and function.name == "str":
                    return str(value)
                if isinstance(value, StartupEnvironment) and value.conversion == "text":
                    if operand not in self.startup_reads:
                        scope.fail(node, "startup environment conversions require a direct environment read")
                    if function.name == "str":
                        fallback = "None" if value.default is None and not value.required else value.default
                        return replace(value, default=fallback)
                    return replace(value, conversion=function.name)
        return MISSING

    def environment(self, node, key, default, scope, allow_startup, *, required=False):
        if not allow_startup:
            scope.fail(node, "startup environment reads require a module or factory state initializer")
        name = self.value(key, scope)
        if type(name) is not str or not name or "\\0" in name or "=" in name:
            scope.fail(key, "startup environment keys must be static nonempty strings without NUL or '='")
        fallback = self.value(default, scope) if default is not None else None
        if fallback is not None and type(fallback) is not str:
            scope.fail(default, "startup environment default must be a static string or None")
        try:
            name.encode("utf-8")
            if fallback is not None:
                fallback.encode("utf-8")
        except UnicodeEncodeError:
            scope.fail(key, "startup environment keys and defaults require valid UTF-8")
        self.startup_reads.add(node)
        return StartupEnvironment(name, fallback, required)

    def path_part(self, node, scope):
        value = self.value(node, scope)
        if not isinstance(value, (str, PurePosixPath)):
            scope.fail(node, "pure path operations require static string or path operands")
        return value

    def static_string(self, node, scope):
        value = self.value(node, scope)
        if type(value) is not str:
            scope.fail(node, "expected a static string")
        return value

    def prefix(self, node, scope):
        value = self.static_string(node, scope)
        if value and (not value.startswith("/") or value.endswith("/") or "{" in value or "}" in value):
            scope.fail(node, "expected an empty prefix or a static absolute prefix without a trailing slash")
        return value

    def value(self, node, scope, *, allow_factory=False, allow_startup=False):
        if isinstance(node, ast.Constant):
            return node.value
        if isinstance(node, ast.Name):
            return self.reference(node, scope)
        config = self.configuration(node, scope, allow_startup=allow_startup)
        if config is not MISSING:
            return config
        if isinstance(node, ast.Attribute):
            return self.reference(node, scope)
        if isinstance(node, (ast.Subscript, ast.BinOp)):
            return self.hint(node, scope)
        if isinstance(node, (ast.List, ast.Tuple, ast.Set)):
            for entry in node.elts:
                self.value(entry, scope, allow_startup=allow_startup)
            return OPAQUE
        if isinstance(node, ast.Dict):
            for key, value in zip(node.keys, node.values):
                if key is None:
                    scope.fail(node, "dynamic mapping expansion is unsupported in declarations")
                self.value(key, scope)
                self.value(value, scope, allow_startup=allow_startup)
            return OPAQUE
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
            if isinstance(node.operand, ast.Constant) and type(node.operand.value) in {int, float}:
                return ast.literal_eval(node)
        if isinstance(node, ast.Call):
            function = self.reference(node.func, scope)
            if function == External("typing.cast"):
                if (len(node.args) != 2 or node.keywords
                        or not isinstance(node.args[0], ast.Subscript)
                        or not isinstance(node.args[0].slice, (ast.Name, ast.Attribute))
                        or not isinstance(node.args[1], (ast.Name, ast.Attribute))):
                    scope.fail(node, "static typing.cast requires type[Model] and a named model class")
                annotation, operand = node.args
                expected = self.hint(annotation, scope).type_ref
                model = self.reference(operand, scope)
                if (not isinstance(model, ModelSchema) or expected != TypeRef(
                        "generic", (TypeRef("model", declaration=model.symbol),), name="type")):
                    scope.fail(node, "typing.cast target type is not proven for the given model")
                return model
            if isinstance(function, External) and function.name in {"fastapi.FastAPI", "fastapi.APIRouter"}:
                return self.router(function.name, node, scope)
            if allow_factory and isinstance(function, Function) and not node.args and not node.keywords:
                return self.factory(function)
            if function == External("pydantic.create_model"):
                return self.create_model(node, scope)
            if function == External("pydantic.Field"):
                return read_field_declaration(node, scope.location)
            if isinstance(function, ModelSchema) or function == External("pydantic.ConfigDict"):
                for argument in node.args:
                    self.value(argument, scope, allow_startup=allow_startup)
                for keyword in node.keywords:
                    if keyword.arg is None:
                        scope.fail(keyword, "dynamic arguments are unsupported in declarations")
                    self.value(keyword.value, scope, allow_startup=allow_startup)
                return OPAQUE
        scope.fail(node, "unsupported dynamic declaration or registration")

    def router(self, constructor, node, scope):
        is_app = constructor == "fastapi.FastAPI"
        if node.args:
            scope.fail(node, "router construction requires named options")
        common = {"dependencies", "redirect_slashes", "deprecated", "include_in_schema"}
        docs_options = {"openapi_url", "docs_url", "redoc_url", "swagger_ui_oauth2_redirect_url"}
        allowed = ({"title", "description", "version", "root_path", "lifespan"} | docs_options
                   if is_app else {"prefix", "tags"})
        keywords = options(node, common | allowed, scope)
        prefix = self.prefix(keywords["prefix"], scope) if "prefix" in keywords else ""
        root = self.prefix(keywords["root_path"], scope) if "root_path" in keywords else ""
        redirect = literal(keywords["redirect_slashes"], bool, scope) if "redirect_slashes" in keywords else True
        dependencies = self.dependency_list(keywords["dependencies"], scope) if "dependencies" in keywords else ()
        for name, value in keywords.items():
            if name not in {"prefix", "root_path", "redirect_slashes", "dependencies", "lifespan"} | docs_options:
                self.metadata(name, value, scope)
        lifespan = None
        if "lifespan" in keywords:
            target = keywords["lifespan"]
            if not (isinstance(target, ast.Constant) and target.value is None):
                function = self.reference(target, scope)
                if not isinstance(function, Function) or not function.async_context_manager:
                    scope.fail(target, "lifespan requires a resolved @asynccontextmanager function")
                lifespan = function.symbol
        framework_routes = self.framework_routes(keywords, scope) if is_app else ()
        instance = scope.symbol(f"<app@{node.lineno}:{node.col_offset}>", node) if is_app else None
        return Router(is_app, prefix, root, redirect, dependencies, framework_routes,
                      instance=instance, lifespan=lifespan)

    def framework_routes(self, keywords, scope):
        paths = {}
        for name, default in (
            ("openapi_url", "/openapi.json"), ("docs_url", "/docs"),
            ("swagger_ui_oauth2_redirect_url", "/docs/oauth2-redirect"), ("redoc_url", "/redoc"),
        ):
            option = keywords.get(name)
            if option is None:
                paths[name] = default
            elif isinstance(option, ast.Constant) and option.value is None:
                paths[name] = None
            else:
                path = literal(option, str, scope)
                if path and (not path.startswith("/") or "{" in path or "}" in path):
                    scope.fail(option, "expected a static absolute framework route path")
                paths[name] = path
        if not paths["openapi_url"]:
            return ()
        if not paths["docs_url"]:
            paths["swagger_ui_oauth2_redirect_url"] = None
        return tuple(FrameworkRoute(path, name) for name, path in paths.items() if path)

    def metadata(self, name, node, scope):
        if name == "tags" and isinstance(node, (ast.Name, ast.Attribute)):
            origin = self.storage_origin(node, scope)
            source = self.state_sources.get(origin)
            if source is not None and isinstance(source.expression, ast.List) and all(
                isinstance(entry, ast.Constant) and isinstance(entry.value, str)
                for entry in source.expression.elts
            ):
                return
            scope.fail(node, "expected a statically declared string list for route tags")
        try:
            ast.literal_eval(node)
        except (ValueError, TypeError):
            scope.fail(node, "expected literal route metadata")

    def parameters(self, node, scope):
        result = []
        args = node.args
        if args.vararg or args.kwarg:
            scope.fail(args.vararg or args.kwarg, "variadic endpoint parameters are unsupported")
        positional = args.posonlyargs + args.args
        defaults = [None] * (len(positional) - len(args.defaults)) + args.defaults
        kinds = ["positional-only"] * len(args.posonlyargs) + ["positional-or-keyword"] * len(args.args)
        kinds += ["keyword-only"] * len(args.kwonlyargs)
        for arg, default, kind in zip(positional + args.kwonlyargs, defaults + args.kw_defaults, kinds):
            hint = self.hint(arg.annotation, scope) if arg.annotation is not None else None
            binding = self.binding(default, scope)
            default_at, literal_default, required_default = None, None, False
            if default is not None and binding is None:
                value = self.value(default, scope)
                if isinstance(value, StartupEnvironment):
                    scope.fail(default, "startup environment values are unsupported in function defaults")
                default_at = scope.location(default)
                required_default = value is Ellipsis
                if not required_default:
                    try:
                        decoded = ast.literal_eval(default) if value is OPAQUE else value
                        literal_default = DefaultValue(default_at, native_default(decoded, default_at))
                    except (ValueError, SyntaxError, DeclarationError):
                        # The final route determines whether this is an HTTP parameter.
                        pass
            if hint and hint.binding:
                if binding is not None:
                    scope.fail(arg, "conflicting parameter bindings")
                binding = hint.binding
            result.append(Parameter(arg.arg, kind, hint.text if hint else None,
                                    ast.unparse(default) if default is not None else None,
                                    binding, scope.location(arg),
                                    element_type(hint.type_ref, hint.fields) if hint else None,
                                    literal_default, default_at, required_default))
        return tuple(result)

    def register(self, function, decorator, scope):
        if not isinstance(decorator, ast.Call) or not isinstance(decorator.func, ast.Attribute):
            scope.fail(decorator, "unsupported function decorator in service declarations")
        router = self.reference(decorator.func.value, scope)
        method = decorator.func.attr
        if method in {"middleware", "exception_handler"}:
            from middleware_plan import exception_handler, http_layer

            if not isinstance(router, Router) or not router.is_app or len(decorator.args) != 1 or decorator.keywords:
                scope.fail(decorator, "expected one static middleware or exception selector on a FastAPI app")
            if method == "middleware":
                if self.value(decorator.args[0], scope) != "http":
                    scope.fail(decorator, "only HTTP middleware is supported")
                router.middleware.append(http_layer(function, self))
            else:
                router.exception_handlers.append(exception_handler(function, decorator.args[0], self))
            return
        if not isinstance(router, Router) or method not in METHODS:
            scope.fail(decorator, "expected a supported route decorator on a resolved FastAPI router")
        keywords = options(decorator, ROUTE_OPTIONS, scope)
        path_node = required_argument(decorator, keywords, "path", scope)
        self.append_route(router, method, function, path_node, keywords, decorator, scope)

    def append_route(self, router, method, function, path_node, keywords, declaration, scope):
        path = self.static_string(path_node, scope)
        if path and not path.startswith("/"):
            scope.fail(path_node, "route path must begin with '/'")
        try:
            compile_path(path)
        except ValueError as error:
            scope.fail(path_node, str(error))
        dependencies = self.dependency_list(keywords["dependencies"], scope) if "dependencies" in keywords else ()
        if "status_code" in keywords:
            status = self.value(keywords["status_code"], scope)
            if isinstance(status, External) and re.fullmatch(r"fastapi\.status\.HTTP_[1-5][0-9]{2}_[A-Z_]+", status.name):
                # Accept only actual status constants from the supported table below.
                status = HTTP_STATUS.get(status.name.removeprefix("fastapi.status.HTTP_"))
            if type(status) is not int or not 100 <= status <= 599:
                scope.fail(keywords["status_code"], "expected a static HTTP status code")
        else:
            status = None
        for key, value in keywords.items():
            if key in ROUTE_METADATA:
                self.metadata(key, value, scope)
        model = self.hint(keywords["response_model"], scope) if "response_model" in keywords else None
        alias_option = keywords.get("response_model_by_alias")
        by_alias = True if alias_option is None else literal(alias_option, bool, scope)
        returns = function.returns
        router.entries.append(Route(method.upper(), path, function.symbol, isinstance(function.node, ast.AsyncFunctionDef),
                                   function.parameters, dependencies, model.text if model else None,
                                   returns.text if returns else None, status, scope.location(declaration),
                                   response_type=element_type(model.type_ref, model.fields) if model else None,
                                   return_type=element_type(returns.type_ref, returns.fields) if returns else None,
                                   response_by_alias=by_alias))

    def add_route(self, call, scope):
        router = self.reference(call.func.value, scope)
        if not isinstance(router, Router):
            scope.fail(call, "add_api_route requires a resolved FastAPI application or router")
        keywords = options(call, ROUTE_OPTIONS | {"endpoint", "methods"}, scope)
        if len(call.args) > 2 or any(isinstance(argument, ast.Starred) for argument in call.args):
            scope.fail(call, "add_api_route expects a static path and endpoint")
        for name, argument in zip(("path", "endpoint"), call.args):
            if name in keywords:
                scope.fail(argument, f"repeated add_api_route {name!r} argument")
            keywords[name] = argument
        if "path" not in keywords or "endpoint" not in keywords:
            scope.fail(call, "add_api_route expects a static path and endpoint")
        path_node = keywords.pop("path")
        endpoint = keywords.pop("endpoint")
        function = self.reference(endpoint, scope)
        if not isinstance(function, Function):
            scope.fail(endpoint, "add_api_route endpoint must be a resolved function")
        method = "get"
        methods = keywords.pop("methods", None)
        if methods is not None and not (isinstance(methods, ast.Constant) and methods.value is None):
            if not isinstance(methods, (ast.List, ast.Tuple)) or len(methods.elts) != 1:
                scope.fail(methods, "add_api_route requires exactly one statically declared HTTP method")
            method = literal(methods.elts[0], str, scope).lower()
            if method not in METHODS:
                scope.fail(methods.elts[0], "unsupported add_api_route HTTP method")
        self.append_route(router, method, function, path_node, keywords, call, scope)

    def include(self, call, scope):
        keywords = options(call, {"router", "prefix", "dependencies", "tags", "deprecated", "include_in_schema"}, scope)
        parent = self.reference(call.func.value, scope)
        child = self.reference(required_argument(call, keywords, "router", scope), scope)
        if not isinstance(parent, Router) or not isinstance(child, Router) or child.is_app:
            scope.fail(call, "include_router requires a resolved APIRouter instance")
        prefix = self.prefix(keywords["prefix"], scope) if "prefix" in keywords else ""
        if contains_router(child, parent):
            scope.fail(call, "cyclic router inclusion")
        # FastAPI checks the child's existing paths against this call's prefix
        # before attaching the parent's own prefix to the live inclusion.
        if not prefix and any(not route.path for route in self.flatten(child)):
            scope.fail(call, "router inclusion cannot have both an empty prefix and an empty child path")
        dependencies = self.dependency_list(keywords["dependencies"], scope) if "dependencies" in keywords else ()
        for key, value in keywords.items():
            if key not in {"prefix", "dependencies"}:
                self.metadata(key, value, scope)
        parent.entries.append(Inclusion(child, prefix, dependencies, scope.location(call)))

    def model(self, node, scope):
        if (node.decorator_list or node.keywords or len(node.bases) != 1
                or self.reference(node.bases[0], scope) != External("pydantic.BaseModel")):
            scope.fail(node, "expected a static Pydantic BaseModel declaration")
        body = Scope(scope.file, scope.module, scope.package, f"{scope.namespace}{node.name}.", scope,
                     lines=scope.lines)
        fields, extra, names = [], "ignore", set()
        for item in node.body:
            if is_passive(item):
                continue
            if (isinstance(item, ast.Assign) and len(item.targets) == 1
                    and isinstance(item.targets[0], ast.Name) and item.targets[0].id == "model_config"):
                body.bind("model_config", OPAQUE, item)
                extra = self.model_extra(item.value, body)
                continue
            if not isinstance(item, ast.AnnAssign) or not isinstance(item.target, ast.Name):
                body.fail(item, "expected a typed model field or static model_config")
            name = item.target.id
            if name == "model_config" or name.startswith("_") or name in names:
                body.fail(item.target, f"unsupported or repeated model field {name!r}")
            names.add(name)
            fields.append(self.model_field(name, item.target, item.annotation, item.value, body))
            if item.value is not None:
                body.bind(name, OPAQUE, item.target)
        return self.remember_model(node.name, node, fields, extra, scope)

    def model_field(self, name, location, annotation, value, scope):
        hint = self.hint(annotation, scope)
        if hint.binding is not None:
            scope.fail(annotation, "request bindings belong on endpoint parameters, not model fields")
        assigned = self.field_declaration(value, scope)
        default = field_default(value, scope.location(value)) if value is not None and assigned is None else ABSENT
        return make_field(name, scope.location(location), hint.type_ref, hint.fields, assigned, default)

    def create_model(self, node, scope):
        if len(node.args) != 1:
            scope.fail(node, "create_model requires one static model name and named field definitions")
        name = self.static_string(node.args[0], scope)
        if not name.isidentifier() or keyword.iskeyword(name) or name.startswith("_"):
            scope.fail(node.args[0], "create_model requires a public model identifier")
        fields, names = [], set()
        for field in node.keywords:
            key = field.arg
            if key is None or key.startswith(("_", "model_")) or key in names:
                scope.fail(field, "unsupported or repeated create_model field or option")
            if not isinstance(field.value, ast.Tuple) or len(field.value.elts) != 2:
                scope.fail(field.value, "create_model field requires a static (type, default) pair")
            annotation, default = field.value.elts
            fields.append(self.model_field(key, field, annotation, default, scope))
            names.add(key)
        return self.remember_model(name, node, fields, "ignore", scope)

    def remember_model(self, name, node, fields, extra, scope):
        symbol = scope.symbol(name, node)
        if self.model_names.setdefault(symbol.name, symbol) != symbol:
            scope.fail(node, "different model declarations share this qualified name")
        schema = ModelSchema(symbol, tuple(fields), extra)
        previous = self.models.setdefault(symbol, schema)
        if schema != previous:
            scope.fail(node, "model declaration has inconsistent static definitions")
        return previous

    def model_extra(self, node, scope):
        if isinstance(node, ast.Call):
            if self.reference(node.func, scope) != External("pydantic.ConfigDict") or node.args:
                scope.fail(node, "expected a static ConfigDict for model_config")
            opts = options(node, {"extra"}, scope)
            extra = literal(opts["extra"], str, scope) if "extra" in opts else "ignore"
        else:
            config = static_literal(node, scope.location(node), "model_config")
            if not isinstance(config, dict) or config.keys() - {"extra"}:
                scope.fail(node, "model_config supports only the static extra policy")
            extra = config.get("extra", "ignore")
        if extra not in ("ignore", "forbid"):
            scope.fail(node, "Native model schemas support extra='ignore' or extra='forbid'")
        return extra

    def assign(self, node, scope):
        targets = node.targets if isinstance(node, ast.Assign) else [node.target]
        annotation = None
        if isinstance(node, ast.AnnAssign):
            annotation = self.hint(node.annotation, scope).type_ref
            if node.value is None:
                if not isinstance(node.target, ast.Name):
                    scope.fail(node.target, "unsupported dynamic assignment or registration")
                return
        allow_factory = all(isinstance(target, ast.Name) for target in targets)
        value = self.value(node.value, scope, allow_factory=allow_factory, allow_startup=True)
        origin = self.storage_origin(node.value, scope)
        startup = any(part in self.startup_reads for part in ast.walk(node.value))
        for target in targets:
            if isinstance(target, ast.Name):
                scope.bind(target.id, value, target)
                scope.initializers[target.id] = node.value
                if origin is None and (value is OPAQUE or value is None
                                       or type(value) in {int, float, bool, str, StartupEnvironment}):
                    origin = scope.symbol(target.id, target)
                    self.state_sources[origin] = StateSource(origin, node.value, scope, startup=startup)
                if origin is not None:
                    scope.storage[target.id] = origin
                    if annotation is not None:
                        self.state_annotations.append((origin, annotation, scope.location(target)))
                continue
            if (isinstance(target, ast.Attribute) and isinstance(target.value, ast.Attribute)
                    and target.value.attr == "state"):
                app = self.reference(target.value.value, scope)
                if isinstance(app, Router) and app.is_app and target.attr not in app.state:
                    if isinstance(value, (Router, PurePosixPath)):
                        scope.fail(target, "cannot store a router or lexical path object in application state")
                    symbol = Symbol(f"{app.instance.name}.state.{target.attr}", scope.location(target))
                    if origin is None:
                        origin = symbol
                        self.state_sources[origin] = StateSource(origin, node.value, scope, app.instance, startup)
                    app.state[target.attr] = StateMember(symbol, origin, annotation)
                    continue
            scope.fail(target, "unsupported dynamic assignment or registration")

    def declaration_condition(self, node, scope):
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.Not):
            return not self.declaration_condition(node.operand, scope)
        value = self.value(node, scope)
        if type(value) is not bool:
            scope.fail(node, "app assembly condition must be a static boolean")
        return value

    def statements(self, statements, scope):
        for node in statements:
            if is_passive(node):
                continue
            if isinstance(node, ast.If):
                branch = node.body if self.declaration_condition(node.test, scope) else node.orelse
                self.statements(branch, scope)
            elif isinstance(node, (ast.Assign, ast.AnnAssign)):
                self.assign(node, scope)
            elif isinstance(node, (ast.Import, ast.ImportFrom)):
                self.imports(node, scope)
            elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                returns = self.hint(node.returns, scope) if node.returns is not None else None
                decorators = node.decorator_list
                async_context = (
                    len(decorators) == 1 and isinstance(decorators[0], (ast.Name, ast.Attribute))
                    and self.reference(decorators[0], scope) == External("contextlib.asynccontextmanager")
                )
                if async_context and not isinstance(node, ast.AsyncFunctionDef):
                    scope.fail(node, "a lifespan context manager must be an async function")
                function = Function(node, scope, scope.symbol(node.name, node), self.parameters(node, scope), returns,
                                    async_context_manager=async_context)
                self.functions[function.symbol] = function
                if not async_context:
                    for decorator in reversed(decorators):
                        self.register(function, decorator, scope)
                scope.bind(node.name, function, node)
            elif isinstance(node, ast.ClassDef):
                scope.bind(node.name, self.model(node, scope), node)
            elif isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
                call = node.value
                member = call.func
                dotenv_call = (
                    isinstance(member, ast.Name) and scope.lookup(member.id) == External("dotenv.load_dotenv")
                    or isinstance(member, ast.Attribute) and member.attr == "load_dotenv"
                    and isinstance(member.value, ast.Name) and scope.lookup(member.value.id) == External("dotenv")
                )
                if self.dotenv_disabled and dotenv_call:
                    if scope.outer is not None or call.args or call.keywords:
                        scope.fail(call, "disabled dotenv supports only a module-level load_dotenv() call")
                    self.uses_disabled_dotenv = True
                    continue
                if not isinstance(call.func, ast.Attribute):
                    scope.fail(call, "unsupported dynamic declaration or registration")
                if call.func.attr == "include_router":
                    self.include(call, scope)
                elif call.func.attr == "add_api_route":
                    self.add_route(call, scope)
                elif call.func.attr == "add_middleware":
                    from middleware_plan import cors

                    app = self.reference(call.func.value, scope)
                    middleware = call.args[0] if call.args else next(
                        (entry.value for entry in call.keywords if entry.arg == "middleware_class"), None
                    )
                    if not isinstance(app, Router) or not app.is_app or middleware is None:
                        scope.fail(call, "add_middleware requires a FastAPI application and static middleware class")
                    if self.reference(middleware, scope) != External("fastapi.middleware.cors.CORSMiddleware"):
                        scope.fail(middleware, "unsupported middleware class")
                    app.middleware.append(cors(call, self, scope))
                elif call.func.attr == "add_exception_handler":
                    from middleware_plan import exception_handler

                    app = self.reference(call.func.value, scope)
                    if not isinstance(app, Router) or not app.is_app or len(call.args) != 2 or call.keywords:
                        scope.fail(call, "add_exception_handler expects an app, exception selector and named handler")
                    handler = self.reference(call.args[1], scope)
                    if not isinstance(handler, Function):
                        scope.fail(call.args[1], "expected a statically resolved exception handler")
                    app.exception_handlers.append(exception_handler(handler, call.args[0], self))
                else:
                    scope.fail(call, "unsupported dynamic declaration or registration")
            else:
                scope.fail(node, "unsupported dynamic declaration or registration")

    def factory_symbols(self, node, enclosing):
        for statement in function_body_nodes(node):
            if isinstance(statement, (ast.Global, ast.Nonlocal)):
                declaration = "global" if isinstance(statement, ast.Global) else "nonlocal"
                enclosing.fail(statement, f"{declaration} declarations are unsupported in static application factories")
        # Use the same source as declaration analysis, including unselected branches.
        if enclosing.symbol_table is None:
            try:
                enclosing.symbol_table = symtable.symtable(self.source_text[enclosing.file], enclosing.file, "exec")
            except SyntaxError as error:
                raise syntax_diagnostic(error) from error
        for table in enclosing.symbol_table.get_children():
            if isinstance(table, symtable.Function) and (table.get_name(), table.get_lineno()) == (
                node.name, node.lineno,
            ):
                return table
        enclosing.fail(node, "cannot resolve the application factory's lexical scope")

    def factory(self, function):
        node, enclosing = function.node, function.scope
        args = node.args
        if (not isinstance(node, ast.FunctionDef) or node.decorator_list or getattr(node, "type_params", ())
                or args.posonlyargs or args.args or args.kwonlyargs or args.vararg or args.kwarg
                or not isinstance(node.body[-1], ast.Return)):
            enclosing.fail(node, "expected a static zero-argument FastAPI factory with a final return")
        if function.symbol in self.factories:
            enclosing.fail(node, "recursive application factories are unsupported")
        table = self.factory_symbols(node, enclosing)
        self.factories.add(function.symbol)
        try:
            index = self.factory_instances.get(function.symbol, 0)
            self.factory_instances[function.symbol] = index + 1
            namespace = f"{node.name}[{index}]" if index else node.name
            scope = Scope(enclosing.file, enclosing.module, enclosing.package,
                          f"{enclosing.namespace}{namespace}.", enclosing, frozenset(table.get_locals()),
                          lines=enclosing.lines, symbol_table=table)
            self.statements(node.body[:-1], scope)
            returned = node.body[-1].value
            result = self.value(returned, scope, allow_factory=True) if returned is not None else None
            if not isinstance(result, Router) or not result.is_app:
                scope.fail(node.body[-1], "factory must return a statically resolved FastAPI application")
            return result
        finally:
            self.factories.remove(function.symbol)

    def flatten(self, router, prefix="", dependencies=(), inclusions=(), parents=()):
        if id(router) in parents:
            raise DeclarationError(inclusions[-1], "cyclic router inclusion")
        prefix += router.prefix
        dependencies += router.dependencies
        for entry in router.entries:
            if isinstance(entry, Inclusion):
                yield from self.flatten(entry.router, prefix + entry.prefix, dependencies + entry.dependencies,
                                        inclusions + (entry.source,), parents + (id(router),))
                continue
            path = prefix + entry.path
            yield replace(entry, path=path, dependencies=dependencies + entry.dependencies, inclusions=inclusions)

    def graph(self, module, requested):
        origin = Scope("pyrustc.toml", "", "", "")
        entry = self.load(module, origin, None).scope
        value = entry.lookup(requested)
        if isinstance(value, Function):
            value = self.factory(value)
        if not isinstance(value, Router) or not value.is_app:
            entry.fail(None, f"{requested!r} must be a statically resolved FastAPI application or factory")
        self.selected_app = value
        routes = tuple(self.flatten(value))
        for route in routes:
            if not route.path:
                raise DeclarationError(route.source, "route path and all prefixes cannot be empty")
            try:
                compile_path(route.path)
            except ValueError as error:
                raise DeclarationError(route.source, str(error)) from error
        return RouteGraph(f"{module}:{requested}", tuple(self.source_text),
                          routes, value.root_path, value.redirect_slashes, value.framework_routes,
                          tuple(self.models.values()), tuple(value.middleware), tuple(value.exception_handlers))


def analyze_routes(root, module, entry):
    return service_analyzer(root, module, entry)[1]


def service_analyzer(root, module, entry, *, locked=None, postgresql=None, dotenv_disabled=False):
    if not MODULE.fullmatch(entry) or any(not MODULE.fullmatch(part) for part in module.split(".")):
        raise ValueError("expected a module:object service entry")
    compatibility = None
    if postgresql is not None:
        from asyncpg_compat import Compatibility

        compatibility = Compatibility(root.resolve(), module, locked, verified_tls=postgresql == "verified_tls")
    analyzer = Analyzer(root, locked, compatibility, dotenv_disabled=dotenv_disabled)
    graph = analyzer.graph(module, entry)
    if compatibility is not None:
        analyzer.source_hashes.update(compatibility.inputs)
    return analyzer, graph
