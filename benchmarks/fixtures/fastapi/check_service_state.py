"""Compare selected service state plans and transitions with pinned FastAPI."""

import argparse
import asyncio
import json
from pathlib import Path
import runpy
import sys
import tempfile
import types
import unittest

from check_model_schema import load_reference
from check_response_projection import flat_module_root
from check_route_graph import FIXTURES, REPO, run_inspector, write
from json_body import TypedRecord
from model_schema import DeclarationError
from oracle import asgi_response
from route_graph import service_analyzer
from service_state import compile_state_plan
from state_initialization import evaluate_initial, materialize_state


SOURCES = {
    "storage.py": "entries: list[int] = [4]\n",
    "bridge.py": "from storage import entries as shared\n",
    "main.py": """\
from fastapi import FastAPI, Request

first_value = 1
from bridge import shared as values
last_value = 2

def make():
    app = FastAPI(openapi_url=None)
    bucket: dict[str, int] = {"fresh": 0}
    app.state.table = bucket
    app.state.mirror = bucket

    @app.post("/push")
    def update(request: Request, amount: int):
        values.append(amount)
        request.app.state.table["fresh"] = amount
        return {"lo": first_value, "hi": last_value, "shared": values, "local": request.app.state.mirror}

    return app

one = make()
two = make()
""",
}
UNRESOLVED = """\
from fastapi import FastAPI, Request
app = FastAPI(openapi_url=None)
app.state.empty = {}

@app.get("/")
def view(request: Request):
    return len(request.app.state.empty)
"""


def plan_at(root, module, entry):
    analyzer, graph = service_analyzer(root, module, entry)
    return compile_state_plan(graph, analyzer), graph.models


class ServiceStateTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        write(self.root, SOURCES)

    def test_initialization_order_and_source_identity(self):
        plan, models = plan_at(self.root, "main", "one")
        self.assertEqual([(step.symbol.name, step.lifetime) for step in plan.initialization], [
            ("main:first_value", "module"), ("storage:entries", "module"),
            ("main:last_value", "module"), ("main:make.bucket", "application"),
        ])
        self.assertEqual(plan.cleanup, tuple(step.symbol for step in reversed(plan.initialization)))
        self.assertEqual({(alias.module, alias.name) for alias in plan.module_aliases
                          if alias.storage.name == "storage:entries"},
                         {("storage", "entries"), ("bridge", "shared"), ("main", "values")})
        table, mirror = plan.members
        self.assertNotEqual(table.symbol, mirror.symbol)
        self.assertEqual(table.storage, mirror.storage)
        self.assertEqual(plan.application_shutdown, (table.storage,))
        self.assertEqual(plan.module_shutdown, tuple(step.symbol for step in reversed(plan.initialization[:-1])))
        self.assertEqual(materialize_state(plan, models)[table.storage], {"fresh": 0})

    def test_distinct_app_instances_share_only_module_state(self):
        first, models = plan_at(self.root, "main", "one")
        second, _ = plan_at(self.root, "main", "two")
        self.assertNotEqual(first.application, second.application)
        self.assertNotEqual(first.members[0].storage, second.members[0].storage)
        modules = {}
        left, right = materialize_state(first, models, modules), materialize_state(second, models, modules)
        entries = next(step.symbol for step in first.initialization if step.symbol.name == "storage:entries")
        self.assertIs(left[entries], right[entries])
        left[first.members[0].storage]["fresh"] = 9
        self.assertEqual(right[second.members[0].storage], {"fresh": 0})
        self.assertEqual(len(modules), 3)

    def test_nested_initializers_preserve_import_order(self):
        write(self.root, {
            "pkg/__init__.py": "first = 1\nfrom . import values\nthird = 3\n",
            "pkg/values.py": "second = 2\n",
            "pkg/nested/__init__.py": "fourth = 4\n",
            "pkg/nested/main.py": "from fastapi import FastAPI\nfifth = 5\napp = FastAPI()\n",
        })
        plan, models = plan_at(self.root, "pkg.nested.main", "app")
        values = materialize_state(plan, models)
        self.assertEqual([(step.symbol.name, values[step.symbol]) for step in plan.initialization], [
            ("pkg:first", 1), ("pkg.values:second", 2), ("pkg:third", 3),
            ("pkg.nested:fourth", 4), ("pkg.nested.main:fifth", 5),
        ])

    def test_unresolved_empty_container_cannot_be_initialized(self):
        write(self.root, {"main.py": UNRESOLVED})
        plan, models = plan_at(self.root, "main", "app")
        self.assertEqual(plan.unresolved, (plan.members[0].storage,))
        self.assertIsNone(plan.initialization[0].type_ref)
        with self.assertRaisesRegex(DeclarationError, "shared state type is unresolved"):
            materialize_state(plan, models)
        write(self.root, {"main.py": UNRESOLVED.replace(
            "    return len", '    request.app.state.empty["key"] = 2\n    return len',
        )})
        plan, models = plan_at(self.root, "main", "app")
        self.assertEqual(plan.unresolved, ())
        self.assertEqual(plan.initialization[0].type_ref.arguments[1].kind, "i64")
        self.assertEqual(materialize_state(plan, models)[plan.members[0].storage], {})

    def test_failed_initialization_publishes_no_new_module_values(self):
        plan, models = plan_at(self.root, "main", "one")
        entries = next(step.symbol for step in plan.initialization if step.symbol.name == "storage:entries")
        existing = {entries: [4, 8]}
        touched = []

        def inject(initial, initialized, schemas):
            touched.append(tuple(initialized))
            if initial.kind == "dict":
                raise MemoryError("injected initializer failure")
            return evaluate_initial(initial, initialized, schemas)

        with self.assertRaisesRegex(MemoryError, "injected initializer failure"):
            materialize_state(plan, models, existing, evaluate=inject)
        self.assertEqual(existing, {entries: [4, 8]})
        self.assertEqual(touched[-1], tuple(step.symbol for step in plan.initialization[:-1]))

    def test_dynamic_keys_type_changes_and_ambiguous_initializers_rejected(self):
        for edit, pattern in (
            (lambda s: s.replace('request.app.state.table["fresh"] = amount',
                                 'setattr(request.app.state, str(amount), amount)'), "dynamic application state key"),
            (lambda s: s.replace('["fresh"] = amount', '["fresh"] = "wrong"'), "incompatible shared state types"),
            (lambda s: s.replace('app.state.mirror = bucket', 'app.state.table = bucket'),
             "unsupported dynamic assignment"),
            (lambda s: s.replace('["fresh"] = amount', '["fresh"] = missing()'), "state write value type is not proven"),
            (lambda s: s.replace('request.app.state.table["fresh"] = amount',
                                 'proxy = [request.app.state.table]\n        proxy[0]["fresh"] = "wrong"'),
             "indirect access through a composite shared state alias"),
        ):
            with self.subTest(pattern=pattern):
                write(self.root, {"main.py": edit(SOURCES["main.py"])})
                with self.assertRaisesRegex(DeclarationError, rf"main\.py:\d+:\d+: .*{pattern}"):
                    plan_at(self.root, "main", "one")

    def test_inspector_and_original_state_types(self):
        command = run_inspector(self.root, "main:one", emit="state")
        self.assertEqual(command.returncode, 0, command.stderr)
        state = json.loads(command.stdout)["state"]
        self.assertEqual(state["members"][0]["storage"]["name"], "main:make.bucket")
        self.assertIn("append", {access["operation"] for access in state["accesses"]})
        for root, module, entry, value_type in (
            (REPO / "examples/inventory-service", "app", "create_app", "i64"),
            (FIXTURES / "a8a", "main", "create_catalog", "model"),
        ):
            plan, _ = plan_at(root, module, entry)
            self.assertEqual(plan.initialization[0].type_ref.arguments[1].kind, value_type)
        self.assertEqual(plan.initialization[0].type_ref.arguments[1].declaration.name, "models:CardInput")


def normalize(value):
    if hasattr(type(value), "model_fields"):
        return normalize(value.model_dump())
    if isinstance(value, list):
        return [normalize(item) for item in value]
    if isinstance(value, dict):
        return {key: normalize(item) for key, item in value.items()}
    return value


def install(plan, models, app, namespaces, module_values=None):
    """Mount development initialization values for the original Python handlers."""
    live = materialize_state(plan, models, module_values)
    schemas = {schema.symbol: schema for schema in models}

    def convert(value):
        if isinstance(value, TypedRecord):
            schema = schemas[value.model]
            module, name = value.model.name.rsplit(":", 1)
            cls = getattr(namespaces[module], name)
            return cls.model_construct(**{field.name: convert(item)
                                          for field, item in zip(schema.fields, value.fields, strict=True)})
        if isinstance(value, list):
            for index, item in enumerate(value):
                value[index] = convert(item)
        elif isinstance(value, dict):
            for key, item in value.items():
                value[key] = convert(item)
        elif isinstance(value, tuple):
            return [convert(item) for item in value]
        return value

    if module_values is None:
        live = {symbol: convert(value) for symbol, value in live.items()}
    for alias in plan.module_aliases:
        setattr(namespaces[alias.module], alias.name, live[alias.storage])
    for member in plan.members:
        setattr(app.state, member.name, live[member.storage])


def compare_requests(reference, candidate, observe, cases):
    assert normalize(observe(reference)) == normalize(observe(candidate)), "initial state differs"
    for method, target, payload, status in cases:
        headers = ((b"content-type", b"application/json"),) if payload else ()
        expected = asyncio.run(asgi_response(reference, method, target, payload, headers))
        actual = asyncio.run(asgi_response(candidate, method, target, payload, headers))
        assert actual == expected and actual[0] == status, (method, target, expected, actual)
        assert normalize(observe(reference)) == normalize(observe(candidate)), (method, target)
    return len(cases)


def compare_apps(external):
    root = REPO / "examples/inventory-service"
    package = types.ModuleType("_state_inventory_reference")
    package.__path__ = [str(root)]
    sys.modules[package.__name__] = package
    module = load_reference(root / "app.py", package.__name__ + ".app")
    original, candidate = module.create_app(), module.create_app()
    plan, models = plan_at(root, "app", "create_app")
    install(plan, models, candidate, {})
    inventory = compare_requests(original, candidate, lambda app: app.state.inventory, (
        ("GET", "/stock/notebook", b"", 200),
        ("POST", "/reservations", b'{"sku":"notebook","units":2}', 201),
        ("GET", "/stock/notebook", b"", 200),
        ("POST", "/reservations", b'{"sku":"notebook","units":4}', 409),
    ))

    root = FIXTURES / "a8a"
    with flat_module_root(root, ("models", "routes")):
        factory = runpy.run_path(str(root / "main.py"))["create_catalog"]
        original, candidate = factory(), factory()
        plan, models = plan_at(root, "main", "create_catalog")
        install(plan, models, candidate, {"models": sys.modules["models"]})
        card = "/api/v1/cards/stateful"
        cards = compare_requests(original, candidate, lambda app: app.state.cards, (
            ("GET", "/api/v1/cards/summary", b"", 200),
            ("POST", card, b'{"details":{"label":"New"},"count":2}', 201),
            ("GET", card, b"", 200),
            ("PUT", card, b'{"details":{"label":"Updated"}}', 200),
            ("GET", card, b"", 200),
            ("DELETE", card, b"", 204),
            ("GET", card, b"", 404),
        ))
    counts = [f"A7-B {inventory}/{inventory}", f"A8-A {cards}/{cards}"]
    if external is not None:
        with flat_module_root(external, ("models",)):
            original = load_reference(external / "main.py", "_state_products_original")
            candidate = load_reference(external / "main.py", "_state_products_candidate")
            plan, models = plan_at(external, "main", "app")
            install(plan, models, candidate.app, {"main": candidate, "models": sys.modules["models"]})
            products = compare_requests(
                original.app, candidate.app, lambda app: original.products if app is original.app else candidate.products,
                (
                    ("GET", "/products/", b"", 200),
                    ("POST", "/products/",
                     b'{"id":15,"name":"Pencil","description":"HB","price":2.5,"quantity":10}', 200),
                    ("GET", "/products/15", b"", 200),
                    ("GET", "/products/", b"", 200),
                    ("GET", "/products/100", b"", 200),
                ),
            )
        counts.append(f"A8-B {products}/{products}")
    print("Original app initial state and sequential state transitions: " + ", ".join(counts) + ".")


def compare_aliases(root):
    write(root, SOURCES)
    with flat_module_root(root, ("storage", "bridge")):
        reference = load_reference(root / "main.py", "_state_alias_reference")
        observed = []
        for app, amount in ((reference.one, 2), (reference.two, 3), (reference.one, 4)):
            observed.append(asyncio.run(asgi_response(app, "POST", f"/push?amount={amount}")))
    with flat_module_root(root, ("storage", "bridge")):
        candidate = load_reference(root / "main.py", "_state_alias_candidate")
        namespaces = {"main": candidate, "storage": sys.modules["storage"], "bridge": sys.modules["bridge"]}
        modules = {}
        for name in ("one", "two"):
            plan, models = plan_at(root, "main", name)
            install(plan, models, getattr(candidate, name), namespaces, modules)
        assert candidate.values is namespaces["storage"].entries is namespaces["bridge"].shared
        observed_candidate = [asyncio.run(asgi_response(app, "POST", f"/push?amount={amount}"))
                              for app, amount in ((candidate.one, 2), (candidate.two, 3), (candidate.one, 4))]
        assert observed_candidate == observed
        assert candidate.values == [4, 2, 3, 4]
        assert candidate.one.state.table is candidate.one.state.mirror
        assert candidate.two.state.table is candidate.two.state.mirror
        assert candidate.one.state.table == {"fresh": 4}
        assert candidate.two.state.table == {"fresh": 3}
    print("Cross-module alias and separate app factory state comparisons: 3/3 match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ServiceStateTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        compare_apps(args.external)
        with tempfile.TemporaryDirectory() as directory:
            compare_aliases(Path(directory))
    return 0


if __name__ == "__main__":
    sys.exit(main())
