"""Verify the static Route Graph independently of Native HTTP code generation."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from oracle import check


FIXTURES = Path(__file__).resolve().parent
REPO = FIXTURES.parents[2]
PACKAGING = REPO / "tools/packaging"
sys.path.insert(0, str(PACKAGING))

from route_graph import DeclarationError, analyze_routes


def write(root, files):
    for name, source in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")


def run_inspector(root, entry, **overrides):
    fields = {"kind": "service", "entry": entry, "name": "route-test"}
    fields.update(overrides)
    config = root / "pyrustc.toml"
    config.write_text(
        "schema_version = 1\n[project]\n"
        + "".join(f"{key} = {json.dumps(value)}\n" for key, value in fields.items())
        + '[build]\nprofile = "native"\ntarget = "x86_64-unknown-linux-gnu"\n',
        encoding="utf-8",
    )
    return subprocess.run(
        [sys.executable, "-B", str(PACKAGING / "cli.py"), "inspect", "--project", str(config), "--emit=routes"],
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


class RouteGraphTests(unittest.TestCase):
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
            ("if True:\n    app.include_router(child)\n", "3:1", "dynamic"),
            ("app.add_api_route('/', handler)\n", "3:1", "dynamic"),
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
    return 0


if __name__ == "__main__":
    sys.exit(main())
