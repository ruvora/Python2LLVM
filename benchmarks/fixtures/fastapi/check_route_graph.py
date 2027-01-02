"""Verify the static Route Graph independently of Native HTTP code generation."""

import argparse
import asyncio
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from textwrap import indent
import unittest

from oracle import check


FIXTURES = Path(__file__).resolve().parent
REPO = FIXTURES.parents[2]
PACKAGING = REPO / "tools/packaging"
sys.path.insert(0, str(PACKAGING))

from route_graph import DeclarationError, analyze_routes, service_analyzer


def write(root, files):
    for name, source in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")


def run_inspector(root, entry, *, emit="routes", service_settings=None, **overrides):
    fields = {"kind": "service", "entry": entry, "name": "route-test"}
    fields.update(overrides)
    config = root / "pyrustc.toml"
    config.write_text(
        "schema_version = 1\n[project]\n"
        + "".join(f"{key} = {json.dumps(value)}\n" for key, value in fields.items())
        + '[build]\nprofile = "native"\ntarget = "x86_64-unknown-linux-gnu"\n'
        + ("" if service_settings is None else "[service]\n" +
           "".join(f"{key} = {json.dumps(value)}\n" for key, value in service_settings.items())),
        encoding="utf-8",
    )
    return subprocess.run(
        [sys.executable, "-B", str(PACKAGING / "cli.py"), "inspect", "--project", str(config), f"--emit={emit}"],
        cwd=root, capture_output=True, text=True, encoding="utf-8", check=False,
    )


MODULES = {
    "demo/__init__.py": "from . import catalog as public\n",
    "demo/catalog.py": """\
import fastapi as framework
from .inner import router as imported_router

def launch():
    service = framework.FastAPI(openapi_url=None, root_path="/edge")
    service.include_router(router=imported_router, prefix="/mounted")

    @service.get("/")
    def root():
        return {"route": "root"}

    return service
""",
    "demo/inner.py": """\
from fastapi import APIRouter as Router, Depends as inject
from typing import Annotated as bind
from . import helper

router = Router(prefix="/parent")
child = Router(prefix="/child")
router.include_router(child, prefix="/include")
Bound = bind[str, inject(helper.value, use_cache=False)]

@child.post("/{label}")
def update(label: str):
    return {"route": "post", "label": label}

@child.get("/{label}")
def fetch(label: str, dependency: Bound):
    return {"route": "dynamic", "label": label}

@child.get(path="/fixed")
def fixed():
    return {"route": "fixed"}

@child.get("/withslash/")
def withslash():
    return {"route": "slash"}

@child.get("/number/{value:int}")
def number(value: int):
    return {"route": "int", "value": value}
""",
    "demo/helper.py": "def value() -> str:\n    return 'token'\n",
}
PREFIX = "/mounted/parent/include/child"

LATE_LOCAL_IMPORT = """\
from fastapi import FastAPI
def create_app():
    app = FastAPI()
    from fastapi import FastAPI
    return app
"""
LATE_LOCAL_TYPE = """\
from fastapi import FastAPI
def create_app():
    app = FastAPI()
    @app.get("/")
    def endpoint(x: int):
        return x
    int = str
    return app
"""
UNATTACHED_SELF_INCLUDE = """\
from fastapi import FastAPI, APIRouter
router = APIRouter()
router.include_router(router)
app = FastAPI()
@app.get("/")
def endpoint():
    return 1
"""
EMPTY_CHILD_PATH = """\
from fastapi import FastAPI, APIRouter
child = APIRouter()
@child.get("")
def handler():
    return 1
parent = APIRouter(prefix="/outer")
parent.include_router(child)
app = FastAPI()
app.include_router(parent)
"""
DUPLICATE_PARAMETER = """\
from fastapi import FastAPI
app = FastAPI()
@app.get("/")
def endpoint(x: int, x: int):
    return 1
"""
DOCS_COLLISIONS = """\
from fastapi import FastAPI
app = FastAPI({options})
@app.get("/docs")
def user_docs():
    return "user docs"
@app.post("/docs")
def write_docs():
    return "write docs"
@app.get("/{{name}}")
def generic(name):
    return name
"""


class RouteGraphTests(unittest.TestCase):
    def test_class_type_annotations_follow_resolved_aliases(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            write(root, {
                "hints.py": "from typing import Type as ClassOf, TypeAlias\nFactoryType: TypeAlias = ClassOf[int]\n",
                "app.py": """\
import typing as tp
from fastapi import FastAPI
from hints import FactoryType

Type = list
app = FastAPI(openapi_url=None)

@app.get("/")
def route() -> int:
    return 42

def factory_hint(a: tp.Type[int], b: FactoryType, c: type[int], d: Type[int]):
    pass
""",
            })
            analyzer, graph = service_analyzer(root, "app", "app")
            helper = next(fn for fn in analyzer.functions.values() if fn.node.name == "factory_hint")
            direct, imported, builtin, shadowed = (p.type_ref for p in helper.parameters)
            self.assertEqual(direct, builtin)
            self.assertEqual(imported, builtin)
            self.assertEqual((builtin.kind, builtin.name, builtin.arguments[0].kind), ("generic", "type", "i64"))
            self.assertEqual(shadowed.kind, "list")
            self.assertEqual([route.path for route in graph.routes], ["/"])

    def test_declaration_cast_preserves_model_identity(self):
        write(self.root, {
            "models.py": """\
from pydantic import BaseModel

class Output(BaseModel):
    value: int
""",
            "app.py": """\
from typing import Type as ClassOf, cast as asserted
from fastapi import FastAPI
from models import Output as Record

ResponseModel = asserted(ClassOf[Record], Record)
app = FastAPI(openapi_url=None)

@app.get("/", response_model=ResponseModel)
def read() -> Record:
    return Record(value=42)
""",
        })
        graph = analyze_routes(self.root, "app", "app")
        self.assertEqual(graph.routes[0].response_model, "models:Output")
        self.assertEqual(len(graph.models), 1)

    def test_declaration_cast_rejects_unproven_models_and_shadowing(self):
        prefix = """\
from typing import cast as asserted
from pydantic import BaseModel

class Output(BaseModel):
    value: int

class Different(BaseModel):
    value: int

"""
        for declarations, message in (
                ("ResponseModel = asserted(type[Output], Different)", "target type is not proven"),
                ("type = list\nResponseModel = asserted(type[Output], Output)", "target type is not proven"),
                ("ResponseModel = asserted(type[Output], Output(value=42))", "requires type"),
                ("def asserted(target, value):\n    return value\n"
                 "ResponseModel = asserted(type[Output], Output)", "ambiguous or rebound declaration")):
            with self.subTest(declarations=declarations):
                write(self.root, {"app.py": prefix + declarations + "\n"})
                with self.assertRaisesRegex(DeclarationError, rf"app\.py:\d+:\d+: .*{message}"):
                    analyze_routes(self.root, "app", "app")

    def test_static_factory_assembles_models_and_routes_in_source_order(self):
        write(self.root, {"app.py": """\
from fastapi import FastAPI
from pydantic import Field, create_model as model_factory

ENABLED = True

def first() -> int:
    return 1

def last() -> int:
    return 3

def create_app():
    app = FastAPI(openapi_url=None)
    app.add_api_route("/first", first)
    if ENABLED:
        Payload = model_factory("Payload", value=(int, Field(..., ge=1)), label=(str, "default"))
        def middle(body: Payload) -> Payload:
            return body
        app.add_api_route(path="/middle", endpoint=middle, methods=["post"], response_model=Payload)
    else:
        raise RuntimeError("an inactive branch must not execute")
    app.add_api_route("/last", endpoint=last, methods=None)
    return app
"""})
        result = run_inspector(self.root, "app:create_app", emit="service-plan")
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)
        self.assertEqual([(route["method"], route["path"]) for route in plan["routes"]],
                         [("GET", "/first"), ("POST", "/middle"), ("GET", "/last")])
        self.assertEqual(len(plan["models"]), 1)
        model = plan["models"][0]
        self.assertEqual(model["symbol"]["name"], "app:create_app.Payload")
        value, label = model["fields"]
        self.assertTrue(value["required"])
        self.assertEqual(value["type_ref"]["constraints"][0]["value"], 1)
        self.assertEqual(label["default"]["value"], "default")

    def test_assembly_rejects_runtime_condition(self):
        write(self.root, {"app.py": """\
from fastapi import FastAPI
from os import getenv

OPTION = getenv("ENABLE_OPTION")
app = FastAPI()
if OPTION:
    @app.get("/option")
    def optional() -> int:
        return 1
"""})
        with self.assertRaisesRegex(DeclarationError, r"app\.py:6:4: app assembly condition must be a static boolean"):
            analyze_routes(self.root, "app", "app")

    def test_inactive_factory_bindings_still_shadow_module_binding(self):
        prefix = """\
from fastapi import FastAPI
ENABLED = True

def create_app():
    if False:
"""
        suffix = """\
    app = FastAPI(openapi_url=None)
    if ENABLED:
        @app.get("/")
        def root() -> int:
            return 1
    return app
"""
        for binding in (
                "ENABLED = False",
                "ENABLED, other = False, 0",
                "[ENABLED, *rest] = [False]",
                "for ENABLED in ():\n    pass",
                "with context() as ENABLED:\n    pass",
                "try:\n    pass\nexcept ValueError as ENABLED:\n    pass",
                "match None:\n    case ENABLED:\n        pass",
                "[(ENABLED := value) for value in ()]",
                "del ENABLED"):
            with self.subTest(binding=binding):
                source = prefix + indent(binding, "        ") + "\n" + suffix
                write(self.root, {"app.py": source})
                line = source.splitlines().index("    if ENABLED:") + 1
                with self.assertRaisesRegex(
                        DeclarationError,
                        rf"app\.py:{line}:8: local declaration 'ENABLED' is used before initialization"):
                    analyze_routes(self.root, "app", "create_app")

    def test_nested_bindings_do_not_shadow_factory_condition(self):
        write(self.root, {"app.py": """\
from fastapi import FastAPI
ENABLED = True

def root() -> int:
    return 1

def create_app():
    def assemble():
        if False:
            def helper():
                ENABLED = False
            [ENABLED for ENABLED in ()]
        app = FastAPI(openapi_url=None)
        if ENABLED:
            app.add_api_route("/", root)
        return app
    return assemble()
"""})
        graph = analyze_routes(self.root, "app", "create_app")
        self.assertEqual([route.path for route in graph.routes], ["/"])

    def test_factory_rejects_explicit_scope_declarations_in_inactive_branches(self):
        prefix = """\
from fastapi import FastAPI

def create_app():
    enabled = True
    def assemble():
        if False:
"""
        suffix = """\
        return FastAPI(openapi_url=None)
    return assemble()
"""
        for declaration in ("global", "nonlocal"):
            with self.subTest(declaration=declaration):
                source = prefix + f"            {declaration} enabled\n" + suffix
                write(self.root, {"app.py": source})
                with self.assertRaisesRegex(
                        DeclarationError, rf"app\.py:7:13: {declaration} declarations are unsupported"):
                    analyze_routes(self.root, "app", "create_app")

    def test_static_registration_and_model_factory_reject_unsupported_options(self):
        prefix = """\
from fastapi import FastAPI
from pydantic import create_model

app = FastAPI()
def endpoint() -> int:
    return 1
"""
        for declarations, diagnostic in (
                ('app.add_api_route("/", endpoint, methods=["GET", "POST"])', "exactly one statically declared"),
                ('app.add_api_route("/", 1)', "statically named declaration"),
                ('Model = create_model("Model", value=(int, str("2")))', "field default"),
                ('Model = create_model("Model", __base__=endpoint)', "unsupported or repeated create_model"),
                ('One = create_model("Model", value=(int, 2))\n'
                 'Two = create_model("Model", value=(str, "second"))', "share this qualified name")):
            with self.subTest(declarations=declarations):
                write(self.root, {"app.py": prefix + declarations + "\n"})
                with self.assertRaisesRegex(DeclarationError, rf"app\.py:\d+:\d+: .*{diagnostic}"):
                    analyze_routes(self.root, "app", "app")

    def test_class_type_rejects_wrong_arity_at_annotation(self):
        source = """\
from typing import Type as ClassOf
from fastapi import FastAPI
app = FastAPI()
def invalid(a: ClassOf[int, str]):
    pass
"""
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            write(root, {"app.py": source})
            with self.assertRaisesRegex(DeclarationError, r"app\.py:4:16: type requires one type argument"):
                analyze_routes(root, "app", "app")

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_a8a(self):
        graph = analyze_routes(FIXTURES / "a8a", "main", "create_catalog")
        self.assertEqual(graph.sources, ("main.py", "routes.py", "models.py"))
        self.assertEqual([route.method for route in graph.routes], ["GET", "POST", "GET", "PUT", "DELETE"])
        prefix = "/api/v1/cards"
        self.assertEqual(graph.routes[0].path, prefix + "/summary")
        self.assertEqual(graph.match("GET", prefix + "/summary").route.endpoint.name, "routes:summary")
        self.assertEqual(graph.match("GET", prefix + "/%62lue").parameters, {"key": "blue"})
        self.assertEqual(graph.match("PATCH", prefix + "/blue").allow, "POST")
        self.assertEqual(graph.routes[1].parameters[-1].binding.target.name, "routes:catalog")
        self.assertEqual(graph.routes[1].response_model, "models:CardView")

    def test_packaged_factory_and_aliases(self):
        write(self.root, MODULES)
        result = run_inspector(self.root, "demo.catalog:launch")
        self.assertEqual(result.returncode, 0, result.stderr)
        graph = json.loads(result.stdout)
        self.assertEqual(graph["sources"], ["demo/__init__.py", "demo/catalog.py", "demo/inner.py", "demo/helper.py"])
        self.assertEqual([route["path"] for route in graph["routes"]],
                         [PREFIX + path for path in ("/{label}", "/{label}", "/fixed", "/withslash/",
                                                     "/number/{value:int}")] + ["/"])
        dependency = graph["routes"][1]["parameters"][-1]["binding"]
        self.assertEqual(dependency["target"]["name"], "demo.helper:value")
        self.assertFalse(dependency["use_cache"])
        self.assertEqual(graph["routes"][1]["endpoint"]["name"], "demo.inner:fetch")
        self.assertEqual([item["file"] for item in graph["routes"][1]["inclusions"]],
                         ["demo/catalog.py", "demo/inner.py"])

    def test_namespace_packages_preserve_symbol_identity_and_sources(self):
        modules = {
            ("framework_ext/" + path): source
            for path, source in MODULES.items()
            if not path.endswith("__init__.py")
        }
        modules["framework_ext/demo/inner.py"] = modules["framework_ext/demo/inner.py"].replace(
            "from . import helper", "import framework_ext.demo.helper as helper"
        )
        write(self.root, modules)
        graph = analyze_routes(self.root, "framework_ext.demo.catalog", "launch")
        self.assertEqual(
            graph.sources,
            ("framework_ext/demo/catalog.py", "framework_ext/demo/inner.py", "framework_ext/demo/helper.py"),
        )
        self.assertEqual(graph.routes[1].endpoint.name, "framework_ext.demo.inner:fetch")
        self.assertEqual(
            graph.routes[1].parameters[-1].binding.target.name, "framework_ext.demo.helper:value"
        )

    def test_regular_module_takes_precedence_over_namespace_directory(self):
        write(self.root, {"demo.py": "", "demo/catalog.py": MODULES["demo/catalog.py"]})
        with self.assertRaisesRegex(DeclarationError, "'demo' is not a package"):
            analyze_routes(self.root, "demo.catalog", "launch")

    def test_namespace_directory_does_not_shadow_external_package(self):
        write(self.root, {
            "fastapi/local.py": "",
            "main.py": "from fastapi import FastAPI\napp = FastAPI()\n",
        })
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual(graph.sources, ("main.py",))

    def test_namespace_directory_does_not_shadow_unsupported_stdlib_module(self):
        write(self.root, {
            "binascii/local.py": "from fastapi import FastAPI\napp = FastAPI()\n",
            "main.py": "from binascii import local\n",
        })
        with self.assertRaisesRegex(DeclarationError, r"main\.py:1:1: unsupported or unresolved import 'binascii'"):
            analyze_routes(self.root, "main", "app")
        with self.assertRaisesRegex(DeclarationError, r"pyrustc\.toml:1:1: cannot resolve local module 'binascii'"):
            analyze_routes(self.root, "binascii.local", "app")

    def test_namespace_directory_does_not_shadow_locked_import_root(self):
        for name in ("starlette", "uvicorn", "opentelemetry", "annotationlib", "compression"):
            with self.subTest(name=name):
                write(self.root, {
                    f"{name}/local.py": "from fastapi import FastAPI\napp = FastAPI()\n",
                    "main.py": f"from {name}.local import app\n",
                })
                with self.assertRaisesRegex(
                    DeclarationError, rf"main\.py:1:1: unsupported or unresolved import '{name}\.local'"
                ):
                    analyze_routes(self.root, "main", "app")
                with self.assertRaisesRegex(
                    DeclarationError, rf"pyrustc\.toml:1:1: cannot resolve local module '{name}'"
                ):
                    analyze_routes(self.root, f"{name}.local", "app")

    def test_regular_package_takes_precedence_over_module(self):
        write(self.root, {"demo.py": "print('module was selected')\n", **MODULES})
        graph = analyze_routes(self.root, "demo.catalog", "launch")
        self.assertEqual(graph.sources[0], "demo/__init__.py")

    def test_package_member_collision_has_source_location(self):
        write(self.root, {
            "pkg/__init__.py": "labels = 1\n",
            "pkg/labels.py": "named = 2\n",
            "main.py": "import pkg.labels as labels\n",
        })
        with self.assertRaisesRegex(DeclarationError, r"main\.py:1:8: ambiguous package member 'pkg.labels'"):
            analyze_routes(self.root, "main", "app")

    def test_namespace_import_cycle_reports_original_source_and_chain(self):
        write(self.root, {
            "pkg/main.py": "from .cycle import value\n",
            "pkg/cycle.py": "from .main import app\nvalue = 1\n",
        })
        with self.assertRaises(DeclarationError) as failure:
            analyze_routes(self.root, "pkg.main", "app")
        self.assertEqual(str(failure.exception).splitlines(), [
            "pkg/cycle.py:1:1: cyclic import of 'pkg.main'",
            "  imported 'pkg.cycle' at pkg/main.py:1:1",
        ])

    def test_named_tags_metadata_through_import_alias(self):
        app = """\
from fastapi import APIRouter, FastAPI
from project_settings import LABELS as tags

app = FastAPI()
router = APIRouter(tags=tags)
@router.get("/health", tags=tags)
def health() -> int:
    return 1
app.include_router(router, prefix="/v1", tags=tags)
"""
        write(self.root, {"main.py": app, "project_settings.py": 'LABELS = ["public"]\n'})
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual([route.path for route in graph.routes], ["/v1/health"])
        write(self.root, {"project_settings.py": "LABELS = [1]\n"})
        with self.assertRaisesRegex(DeclarationError, r"main\.py:5:\d+: expected a statically declared string list"):
            analyze_routes(self.root, "main", "app")

    def test_fastapi_constructor_rejects_router_tags_option(self):
        write(self.root, {"main.py": "from fastapi import FastAPI\napp = FastAPI(tags=['public'])\n"})
        with self.assertRaisesRegex(DeclarationError, r"main\.py:2:15: unsupported or repeated declaration option tags"):
            analyze_routes(self.root, "main", "app")

    def test_unresolved_import_names_original_source_and_chain(self):
        write(self.root, {
            "main.py": "from pkg import routes\n",
            "pkg/routes.py": "from .policy import rules\n",
            "pkg/policy.py": "import unknown_vendor\n",
        })
        with self.assertRaises(DeclarationError) as failure:
            analyze_routes(self.root, "main", "app")
        message = str(failure.exception).splitlines()
        self.assertEqual(message, [
            "pkg/policy.py:1:8: unsupported or unresolved import 'unknown_vendor'",
            "  imported 'pkg.policy' at pkg/routes.py:1:1",
            "  imported 'pkg.routes' at main.py:1:17",
        ])

    def test_exact_routes_change_with_source(self):
        write(self.root, MODULES)
        baseline = analyze_routes(self.root, "demo.catalog", "launch")
        (self.root / "demo/helper.py").rename(self.root / "demo/supply.py")
        changed = MODULES["demo/inner.py"].replace(". import helper", ". import supply as helper")
        changed = changed.replace("def fixed():\n    return {\"route\": \"fixed\"}\n", "def renamed():\n    return {}\n")
        changed = changed.replace('"/fixed"', '"/renamed"')
        changed = changed.split('@child.get("/withslash/")')[0]
        changed += '@child.delete("/added")\ndef added():\n    return "new"\n'
        write(self.root, {"demo/inner.py": changed})
        updated = analyze_routes(self.root, "demo.catalog", "launch")
        self.assertNotEqual(baseline, updated)
        self.assertIn("demo/supply.py", updated.sources)
        self.assertEqual(updated.routes[1].parameters[-1].binding.target.name, "demo.supply:value")
        self.assertEqual(updated.routes[2].endpoint.name, "demo.inner:renamed")
        self.assertEqual(updated.routes[2].path, PREFIX + "/renamed")
        self.assertEqual(updated.routes[3].method, "DELETE")
        self.assertEqual(updated.routes[3].path, PREFIX + "/added")
        self.assertFalse(any(route.path.endswith("/withslash/") for route in updated.routes))

    def test_located_dynamic_and_ambiguous_declarations(self):
        head = "from fastapi import FastAPI\napp = FastAPI()\n"
        cases = [
            ("if True:\n    app.include_router(child)\n", "4:24", "unresolved declaration 'child'"),
            ("app.add_api_route('/', handler)\n", "3:24", "unresolved declaration 'handler'"),
            ("app = FastAPI()\n", "3:1", "ambiguous"),
            ("from thing import *\n", "3:19", "wildcard"),
            ("def hidden(value=app.add_api_route('/', handler)):\n    pass\n", "3:18", "static member"),
        ]
        write(self.root, {"thing.py": ""})
        for snippet, location, message in cases:
            with self.subTest(snippet=snippet):
                write(self.root, {"main.py": head + snippet})
                result = run_inspector(self.root, "main:app")
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"P180-S02 main.py:{location}:", result.stderr)
                self.assertIn(message, result.stderr)
                self.assertEqual(result.stdout, "")

    def test_same_spelling_is_not_a_framework_binding(self):
        write(self.root, {
            "annotations.py": "def Depends(fn):\n    return fn\n",
            "main.py": """\
from fastapi import FastAPI, Depends as actual
from annotations import Depends
from typing import Annotated

app = FastAPI()
def dependency() -> int:
    return 1

@app.get("/")
def endpoint(value: Annotated[int, actual(dependency)]):
    return value
""",
        })
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual(graph.routes[0].parameters[0].binding.target.name, "main:dependency")
        path = self.root / "main.py"
        path.write_text(path.read_text().replace("actual(dependency)", "Depends(dependency)"))
        with self.assertRaisesRegex(DeclarationError, r"main\.py:10:36: unsupported dynamic"):
            analyze_routes(self.root, "main", "app")
        write(self.root, {"fastapi.py": "def FastAPI():\n    return None\n",
                          "main.py": "from fastapi import FastAPI\napp = FastAPI()\n"})
        with self.assertRaisesRegex(DeclarationError, r"fastapi\.py:2:5:"):
            analyze_routes(self.root, "main", "app")

    def test_inventory_original_flat_manifest(self):
        root = REPO / "examples/inventory-service"
        graph = analyze_routes(root, "app", "create_app")
        self.assertEqual([(route.method, route.path) for route in graph.routes],
                         [("GET", "/stock/{sku}"), ("POST", "/reservations")])
        self.assertEqual(graph.routes[0].parameters[-1].binding.target.name, "dependencies:visit")
        self.assertFalse(graph.routes[0].parameters[-1].binding.use_cache)
        self.assertEqual(graph.routes[1].status_code, 201)

    def test_no_registration_executes_in_inspector(self):
        write(self.root, {"main.py": """\
from fastapi import FastAPI
app = FastAPI()
open("executed", "w")
"""})
        result = run_inspector(self.root, "main:app")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("main.py:3:1:", result.stderr)
        self.assertFalse((self.root / "executed").exists())

    def test_factory_local_import_before_initialization(self):
        for source, location, name in (
            (LATE_LOCAL_IMPORT, "3:11", "FastAPI"),
            ("""\
import fastapi as framework
def create_app():
    app = framework.FastAPI()
    import fastapi as framework
    return app
""", "3:11", "framework"),
            ("""\
import fastapi
def create_app():
    app = fastapi.FastAPI()
    import fastapi.status
    return app
""", "3:11", "fastapi"),
        ):
            with self.subTest(name=name):
                write(self.root, {"main.py": source})
                with self.assertRaisesRegex(
                    DeclarationError, rf"main\.py:{location}: local declaration '{name}' is used before initialization",
                ):
                    analyze_routes(self.root, "main", "create_app")
        source = LATE_LOCAL_IMPORT.replace(
            "    app = FastAPI()\n    from fastapi import FastAPI",
            "    from fastapi import FastAPI\n    app = FastAPI()",
        )
        write(self.root, {"main.py": source})
        self.assertEqual(analyze_routes(self.root, "main", "create_app").routes, ())

    def test_uninitialized_local_never_uses_builtin(self):
        for source in (
            LATE_LOCAL_TYPE,
            LATE_LOCAL_TYPE.replace("    int = str\n", "").replace('    @app.get("/")', '    int: str\n    @app.get("/")'),
        ):
            with self.subTest(source=source):
                write(self.root, {"main.py": source})
                with self.assertRaisesRegex(DeclarationError, r"main\.py:[56]:21: local declaration 'int'"):
                    analyze_routes(self.root, "main", "create_app")

    def test_compile_validation_reports_original_source(self):
        write(self.root, {"main.py": "import service as local\napp = local.app\n",
                          "service.py": DUPLICATE_PARAMETER})
        result = run_inspector(self.root, "main:app")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertRegex(result.stderr, r"^P180-S01 service\.py:4:\d+: SyntaxError: duplicate (argument|parameter) 'x'")
        self.assertEqual(result.stdout, "")

    def test_unattached_self_include(self):
        write(self.root, {"main.py": UNATTACHED_SELF_INCLUDE})
        with self.assertRaisesRegex(DeclarationError, r"main\.py:3:1: cyclic router"):
            analyze_routes(self.root, "main", "app")

    def test_cyclic_router_inclusion(self):
        write(self.root, {"main.py": """\
from fastapi import FastAPI, APIRouter
app = FastAPI()
first = APIRouter()
second = APIRouter()
app.include_router(first)
first.include_router(second)
second.include_router(first)
"""})
        with self.assertRaisesRegex(DeclarationError, r"main\.py:7:1: cyclic router"):
            analyze_routes(self.root, "main", "app")

    def test_empty_include_is_checked_before_parent_prefix(self):
        write(self.root, {"main.py": EMPTY_CHILD_PATH})
        with self.assertRaisesRegex(DeclarationError, r"main\.py:7:1: .*empty prefix and an empty child path"):
            analyze_routes(self.root, "main", "app")
        source = EMPTY_CHILD_PATH.replace("parent.include_router(child)", 'parent.include_router(child, prefix="/inside")')
        write(self.root, {"main.py": source})
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual([route.path for route in graph.routes], ["/outer/inside"])

    def test_late_router_addition_still_updates_inclusion(self):
        source = EMPTY_CHILD_PATH.replace(
            '@child.get("")\ndef handler():\n    return 1\n', "",
        ) + '@child.get("")\ndef handler():\n    return 1\n'
        write(self.root, {"main.py": source})
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual([route.path for route in graph.routes], ["/outer"])

    def test_framework_route_order_and_dispatch(self):
        write(self.root, {"main.py": DOCS_COLLISIONS.format(options="")})
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual([route.path for route in graph.framework_routes],
                         ["/openapi.json", "/docs", "/docs/oauth2-redirect", "/redoc"])
        for method in ("GET", "HEAD"):
            match = graph.match(method, "/docs")
            self.assertEqual(match.framework_route.purpose, "docs_url")
            self.assertIsNone(match.route)
        self.assertEqual(graph.match("GET", "/redoc").framework_route.purpose, "redoc_url")
        self.assertEqual(graph.match("POST", "/docs").route.endpoint.name, "main:write_docs")
        partial = graph.match("DELETE", "/docs")
        self.assertEqual(partial.status, 405)
        self.assertEqual(set(partial.allow.split(", ")), {"GET", "HEAD"})
        self.assertEqual(graph.match("GET", "/docs/").location, "/docs")

    def test_framework_route_configuration(self):
        for options, paths, docs_endpoint in (
            ('docs_url="/help"', ["/openapi.json", "/help", "/docs/oauth2-redirect", "/redoc"], "main:user_docs"),
            ("openapi_url=None", [], "main:user_docs"),
            ("docs_url=None", ["/openapi.json", "/redoc"], "main:user_docs"),
            ("redoc_url=None, swagger_ui_oauth2_redirect_url=None", ["/openapi.json", "/docs"], None),
        ):
            with self.subTest(options=options):
                write(self.root, {"main.py": DOCS_COLLISIONS.format(options=options)})
                graph = analyze_routes(self.root, "main", "app")
                self.assertEqual([route.path for route in graph.framework_routes], paths)
                match = graph.match("GET", "/docs")
                self.assertEqual(match.route.endpoint.name if match.route else None, docs_endpoint)
                if "/help" in paths:
                    self.assertEqual(graph.match("GET", "/help").framework_route.purpose, "docs_url")

    def test_root_and_converter(self):
        write(self.root, MODULES)
        graph = analyze_routes(self.root, "demo.catalog", "launch")
        self.assertEqual(graph.match("GET", "/edge/").route.endpoint.name, "demo.catalog:launch.root")
        self.assertEqual(graph.match("GET", "/edge" + PREFIX + "/number/123").parameters, {"value": 123})
        self.assertEqual(graph.match("GET", "/edge" + PREFIX + "/number/-1").status, 404)
        self.assertEqual(graph.match("GET", "/edge" + PREFIX + "/%2561").parameters, {"label": "%61"})
        self.assertEqual(graph.match("GET", "/edged" + PREFIX + "/fixed").status, 404)

    def test_redirect_setting_and_partial_match(self):
        write(self.root, {"main.py": """\
from fastapi import FastAPI
app = FastAPI(redirect_slashes=False)
@app.get("/direct/")
def target():
    return 1
"""})
        graph = analyze_routes(self.root, "main", "app")
        self.assertEqual(graph.match("GET", "/direct").status, 404)
        self.assertEqual(graph.match("OPTIONS", "/direct/").allow, "GET")

    def test_status_and_route_dependency_order(self):
        write(self.root, {"main.py": """\
from fastapi import APIRouter, Depends, FastAPI, status as http_status

def app_hook() -> str:
    return "app"

def include_hook() -> str:
    return "include"

def router_hook() -> str:
    return "router"

def route_hook() -> str:
    return "route"

app = FastAPI(dependencies=[Depends(app_hook)])
router = APIRouter(dependencies=[Depends(router_hook)])
app.include_router(router, dependencies=[Depends(include_hook)])

@router.post("/", status_code=http_status.HTTP_201_CREATED, dependencies=[Depends(route_hook)])
def submit() -> str:
    return "ok"
"""})
        graph = analyze_routes(self.root, "main", "app")
        route = graph.routes[0]
        self.assertEqual(route.status_code, 201)
        self.assertEqual([dep.target.name for dep in route.dependencies],
                         ["main:app_hook", "main:include_hook", "main:router_hook", "main:route_hook"])


def compare_tcp(root):
    write(root, MODULES)
    graph = analyze_routes(root, "demo.catalog", "launch")
    prefix = "/edge" + PREFIX
    cases = [
        ("A1-TCP-01", "GET", "/edge/", "demo.catalog:launch.root", {"route": "root"}),
        ("A1-TCP-02", "GET", prefix + "/fixed", "demo.inner:fetch", {"route": "dynamic", "label": "fixed"}),
        ("A1-TCP-03", "POST", prefix + "/fixed", "demo.inner:update", {"route": "post", "label": "fixed"}),
        ("A1-TCP-04", "GET", prefix + "/number/007", "demo.inner:number", {"route": "int", "value": 7}),
        ("A1-TCP-05", "GET", prefix + "/number/-7", 404, {"detail": "Not Found"}),
        ("A1-TCP-06", "PATCH", prefix + "/fixed", 405, None),
        ("A1-TCP-07", "HEAD", prefix + "/fixed", 405, None),
        ("A1-TCP-08", "GET", prefix + "/fixed/", 307, None),
        ("A1-TCP-09", "PATCH", prefix + "/fixed/", 307, None),
        ("A1-TCP-10", "GET", prefix + "/%2561", "demo.inner:fetch", {"route": "dynamic", "label": "%61"}),
        ("A1-TCP-11", "GET", prefix + "/%2F", 404, {"detail": "Not Found"}),
        ("A1-TCP-12", "GET", "/edged" + PREFIX + "/fixed", 404, {"detail": "Not Found"}),
        ("A1-TCP-13", "GET", prefix + "/fixed/?x=1", 307, None),
        ("A1-TCP-14", "GET", prefix + "/withslash/", "demo.inner:withslash", {"route": "slash"}),
    ]
    assertions = []
    for label, method, target, endpoint_or_status, body in cases:
        match = graph.match(method, target)
        actual = match.route.endpoint.name if match.status is None else match.status
        assert actual == endpoint_or_status, (label, match, endpoint_or_status)
        if match.status == 405:
            expected = None if method == "HEAD" else {"detail": "Method Not Allowed"}
            expectation = lambda value, headers, allow=match.allow, expected=expected: (
                headers.get("Allow") == allow and value == expected
            )
        elif match.status == 307:
            expectation = lambda value, headers, location=match.location: (
                value is None and headers["Location"].endswith(location)
            )
        else:
            expectation = body
        assertions.append((label, method, target, None, match.status or 200, expectation))
    check(root, "demo.catalog:launch", True, assertions, "/edge/")


def compare_external(root):
    graph = analyze_routes(root, "main", "app")
    assert [(route.method, route.path) for route in graph.routes] == [
        ("GET", "/"), ("GET", "/products/"), ("GET", "/products/{product_id}"), ("POST", "/products/"),
    ]
    assert graph.match("GET", "/products").location == "/products/"
    assert graph.match("DELETE", "/products/9").allow == "GET"
    assert graph.match("GET", "/products/9").route.endpoint.name == "main:get_product_by_id"
    with tempfile.TemporaryDirectory() as directory:
        project = Path(directory)
        for name in ("main.py", "models.py"):
            shutil.copyfile(root / name, project / name)
        result = run_inspector(project, "main:app")
        assert result.returncode == 0, result.stderr
        inspected = json.loads(result.stdout)
        assert [(route["method"], route["path"]) for route in inspected["routes"]] == [
            (route.method, route.path) for route in graph.routes
        ]
    print("A8-B original source: 4 routes and 3 dispatch assertions matched.")


async def response_head(app, method, path):
    headers = {}
    status = None

    async def send(message):
        nonlocal status
        if message["type"] == "http.response.start":
            status = message["status"]
            headers.update({key.decode(): value.decode() for key, value in message["headers"]})

    async def receive():
        return {"type": "http.request", "body": b"", "more_body": False}

    await app({
        "type": "http", "http_version": "1.1", "scheme": "http", "method": method, "path": path,
        "query_string": b"", "headers": [(b"host", b"testserver")], "server": ("testserver", 80),
    }, receive, send)
    return status, headers


def compare_review_boundaries(root):
    from fastapi.exceptions import FastAPIError

    for source, error, text in (
        (LATE_LOCAL_IMPORT, UnboundLocalError, "FastAPI"),
        (UNATTACHED_SELF_INCLUDE, AssertionError, "into itself"),
        (EMPTY_CHILD_PATH, FastAPIError, "Prefix and path cannot be both empty"),
        (DUPLICATE_PARAMETER, SyntaxError, "duplicate"),
    ):
        namespace = {}
        try:
            exec(compile(source, "<review fixture>", "exec", dont_inherit=True), namespace)
            if "create_app" in namespace:
                namespace["create_app"]()
        except error as failure:
            assert text in str(failure), failure
        else:
            raise AssertionError(f"Expected {error.__name__}: {text}")

    for options, method, path, status, expected in (
        ("", "GET", "/docs", 200, "docs_url"),
        ("", "HEAD", "/docs", 200, "docs_url"),
        ("", "POST", "/docs", 200, "main:write_docs"),
        ("", "DELETE", "/docs", 405, "docs_url"),
        ("", "GET", "/redoc", 200, "redoc_url"),
        ('docs_url="/help"', "GET", "/help", 200, "docs_url"),
        ('docs_url="/help"', "GET", "/docs", 200, "main:user_docs"),
        ("openapi_url=None", "GET", "/docs", 200, "main:user_docs"),
    ):
        source = DOCS_COLLISIONS.format(options=options)
        write(root, {"main.py": source})
        match = analyze_routes(root, "main", "app").match(method, path)
        selected = match.framework_route.purpose if match.framework_route else match.route.endpoint.name
        assert selected == expected, (method, path, selected)
        assert (match.status or 200) == status, match
        namespace = {}
        exec(compile(source, "<review fixture>", "exec", dont_inherit=True), namespace)
        observed, headers = asyncio.run(response_head(namespace["app"], method, path))
        assert observed == status, (method, path, observed)
        if status == 405:
            assert set(headers["allow"].replace(" ", "").split(",")) == set(match.allow.split(", ")), headers
        elif match.framework_route:
            assert headers["content-type"].startswith("text/html"), headers
        else:
            assert headers["content-type"] == "application/json", headers
    print("Review boundaries: 4 CPython/FastAPI initialization and 8 ASGI route cases matched.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--external", type=Path)
    parser.add_argument("--tcp", action="store_true")
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(RouteGraphTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.external:
        compare_external(args.external)
    if args.tcp:
        with tempfile.TemporaryDirectory() as directory:
            compare_tcp(Path(directory))
        with tempfile.TemporaryDirectory() as directory:
            compare_review_boundaries(Path(directory))
    return 0


if __name__ == "__main__":
    sys.exit(main())
