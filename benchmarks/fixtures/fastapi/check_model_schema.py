"""Verify structured model IR, optionally against the pinned Pydantic reference."""

import argparse
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import types
import unittest

from check_route_graph import FIXTURES, REPO, analyze_routes, run_inspector, write
from model_schema import DeclarationError, LENGTH_CONSTRAINTS, NUMERIC_CONSTRAINTS


INVENTORY = REPO / "examples/inventory-service"
NEW_MODELS = """\
from pydantic import BaseModel as Record, ConfigDict as Rules, Field as Limit
from typing import Annotated as With, List, Optional

class Label(Record):
    text: str = Limit(min_length=3, max_length=20)

Copies = With[int, Limit(ge=2, alias="count")]

class Parcel(Record):
    model_config = Rules(extra="forbid")
    mark: Label
    pieces: Copies = Limit(1, ge=4, validation_alias="incoming")
    box: Optional[Label]
    remarks: List[Optional[str]] = ["ready", None]
    fragile: bool = False
    width: float = Limit(1.25, gt=0, le=4.5)
    runs: list[With[int, Limit(multiple_of=2)]] = Limit([2, 4], min_length=1)
    private: str = Limit("internal", exclude=True)
    display: With[str, Limit(alias="tag")] = Limit("new", validation_alias=None)
    ratio: With[float, Limit(default=0.5)] = Limit(...)
"""
NEW_APP = """\
from fastapi import FastAPI
from models import Parcel
app = FastAPI()

@app.post("/new", response_model=list[Parcel])
def create(payload: Parcel) -> list[Parcel]:
    return [payload]
"""


def models(graph):
    return {model.symbol.name: model for model in graph.models}


def field_map(schema):
    return {field.name: field for field in schema.fields}


def new_graph(root, declarations=NEW_MODELS, app=NEW_APP):
    write(root, {"models.py": declarations, "main.py": app})
    return analyze_routes(root, "main", "app")


class ModelSchemaTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_inventory_model_types_and_projection_contract(self):
        graph = analyze_routes(INVENTORY, "app", "create_app")
        schemas = models(graph)
        request = schemas["reservations:ReservationInput"]
        response = schemas["reservations:ReservationPublic"]
        sku, units = request.fields
        self.assertEqual(request.extra, "forbid")
        self.assertEqual((sku.name, sku.type_ref.kind, sku.storage), ("sku", "str", "owned"))
        self.assertEqual((sku.type_ref.constraints[0].kind, sku.type_ref.constraints[0].value), ("min_length", 1))
        self.assertEqual((units.name, units.type_ref.kind, units.storage), ("units", "i64", "value"))
        self.assertEqual((units.type_ref.constraints[0].kind, units.type_ref.constraints[0].value), ("ge", 1))
        self.assertTrue(units.required)
        self.assertEqual([field.name for field in response.fields], ["sku", "reserved", "remaining", "visits"])
        self.assertEqual(response.fields[-1].type_ref.arguments[0].kind, "i64")
        route = graph.routes[1]
        self.assertIs(route.parameters[0].type_ref.declaration, request.symbol)
        self.assertIs(route.response_type.declaration, response.symbol)

    def test_card_defaults_sources_and_nested_symbols(self):
        graph = analyze_routes(FIXTURES / "a8a", "main", "create_catalog")
        schemas = models(graph)
        details = schemas["models:Details"]
        label, note = details.fields
        self.assertEqual((label.source.file, label.source.line, label.source.column), ("models.py", 5, 5))
        self.assertEqual((label.type_ref.constraints[0].kind, label.type_ref.constraints[0].source.column),
                         ("min_length", 35))
        self.assertTrue(label.required)
        self.assertIsNone(label.default)
        self.assertTrue(note.nullable)
        self.assertFalse(note.required)
        self.assertIsNone(note.default.value)
        model, copies, tags = schemas["models:CardInput"].fields
        self.assertIs(model.type_ref.declaration, details.symbol)
        self.assertEqual((copies.default.value, copies.validation_alias, copies.serialization_alias),
                         (1, "count", "count"))
        self.assertEqual((tags.default.value, tags.type_ref.arguments[0].kind), ((), "str"))
        self.assertEqual(graph.routes[1].return_type.kind, "generic")
        self.assertEqual(graph.routes[1].return_type.arguments[1].kind, "union")

    def test_new_field_forms_and_constraint_precedence(self):
        graph = new_graph(self.root)
        schema = models(graph)["models:Parcel"]
        parcel = field_map(schema)
        self.assertEqual([field.name for field in schema.fields],
                         ["mark", "pieces", "box", "remarks", "fragile", "width", "runs", "private", "display", "ratio"])
        self.assertEqual((parcel["pieces"].validation_alias, parcel["pieces"].serialization_alias), ("incoming", "count"))
        self.assertEqual(parcel["pieces"].default.value, 1)
        self.assertEqual(parcel["pieces"].type_ref.constraints[0].value, 2)
        self.assertTrue(parcel["box"].required and parcel["box"].nullable)
        self.assertEqual(parcel["remarks"].default.value, ("ready", None))
        self.assertIs(parcel["fragile"].default.value, False)
        self.assertEqual(parcel["width"].type_ref.kind, "f64")
        self.assertEqual(parcel["runs"].type_ref.arguments[0].constraints[0].kind, "multiple_of")
        self.assertEqual(parcel["runs"].type_ref.constraints[0].kind, "min_length")
        self.assertTrue(parcel["private"].exclude)
        self.assertEqual(parcel["display"].validation_alias, "tag")
        self.assertEqual(parcel["ratio"].default.value, 0.5)
        self.assertIs(graph.routes[0].response_type.arguments[0].declaration, schema.symbol)

    def test_renamed_reordered_and_reconstrained_models(self):
        base = new_graph(self.root)
        changed = NEW_MODELS.replace("Label", "Heading").replace("Parcel", "Manifest").replace(
            "min_length=3", "min_length=5"
        ).replace(
            "    mark: Heading\n    pieces: Copies = Limit(1, ge=4, validation_alias=\"incoming\")\n",
            '    amount: Copies = Limit(1, ge=4, validation_alias="quantity")\n    title: Heading\n',
        ).replace("Limit(ge=2", "Limit(ge=6")
        graph = new_graph(self.root, changed, NEW_APP.replace("Parcel", "Manifest"))
        schema = models(graph)["models:Manifest"]
        amount, heading = schema.fields[:2]
        self.assertEqual([amount.name, heading.name], ["amount", "title"])
        self.assertEqual((amount.validation_alias, amount.type_ref.constraints[0].value), ("quantity", 6))
        self.assertEqual(heading.type_ref.declaration.name, "models:Heading")
        self.assertEqual(models(graph)["models:Heading"].fields[0].type_ref.constraints[0].value, 5)
        self.assertNotEqual(base.models, graph.models)

    def test_schema_inspector(self):
        new_graph(self.root)
        result = run_inspector(self.root, "main:app", emit="schemas")
        self.assertEqual(result.returncode, 0, result.stderr)
        output = json.loads(result.stdout)
        self.assertEqual(output["entry"], "main:app")
        self.assertEqual(output["models"][1]["symbol"]["name"], "models:Parcel")
        self.assertEqual(output["models"][1]["fields"][3]["default"]["value"], ["ready", None])

    def test_same_model_name_in_different_modules_uses_declaration_identity(self):
        write(self.root, {
            "outgoing.py": "from pydantic import BaseModel\nclass Row(BaseModel):\n    text: str\n",
            "incoming.py": "from pydantic import BaseModel\nclass Row(BaseModel):\n    count: int\n",
            "main.py": """\
from fastapi import FastAPI
from incoming import Row as Input
from outgoing import Row as Output
app = FastAPI()

@app.post("/", response_model=Output)
def submit(request: Input) -> Output:
    return Output(text=str(request.count))
""",
        })
        graph = analyze_routes(self.root, "main", "app")
        output = models(graph)["outgoing:Row"]
        incoming = models(graph)["incoming:Row"]
        route, = graph.routes
        self.assertIs(route.response_type.declaration, output.symbol)
        self.assertIs(route.return_type.declaration, output.symbol)
        self.assertIs(route.parameters[0].type_ref.declaration, incoming.symbol)

    def test_unsupported_schema_declarations_have_locations(self):
        head = "from fastapi import FastAPI\nimport pydantic\nfrom pydantic import BaseModel, ConfigDict, Field\n"
        tail = "\napp = FastAPI()\n"
        cases = (
            ("    score: int = Field(default_factory=int)", "default_factory"),
            ("    score: int = '7'", "without coercion"),
            ("    score: int = 9223372036854775808", "Native scalar"),
            ("    score: int = 1.5", "without coercion"),
            ("    score: str = Field(ge=1)", "requires a numeric type"),
            ("    score: int = Field(min_length=1)", "requires str or list"),
            ("    score: str = Field(pattern='[a-z]')", "Field option pattern"),
            ("    score: int | str", "unsupported model field type 'union'"),
            ("    model_config = ConfigDict(extra='allow')", "extra='ignore' or extra='forbid'"),
            ("    _private: str = 'x'", "unsupported or repeated model field"),
            ("    @pydantic.field_validator('value')\n    def check(cls, value: str) -> str:\n        return value",
             "expected a typed model field"),
        )
        for member, diagnostic in cases:
            with self.subTest(member=member):
                write(self.root, {"main.py": head + "class Example(BaseModel):\n" + member + tail})
                line = 6 if member.startswith("    @") else 5
                with self.assertRaisesRegex(DeclarationError, rf"main\.py:{line}:\d+: .*" + diagnostic):
                    analyze_routes(self.root, "main", "app")


def load_reference(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def compare_type(type_ref, core, definitions):
    while core["type"] == "default":
        core = core["schema"]
    kinds = {"i64": "int", "f64": "float", "str": "str", "bool": "bool", "optional": "nullable", "list": "list"}
    if type_ref.kind == "model":
        if core["type"] == "definition-ref":
            core = definitions[core["schema_ref"]]
        assert core["type"] == "model" and core["cls"].__name__ == type_ref.declaration.name.split(":")[-1], core
    else:
        assert core["type"] == kinds[type_ref.kind], (type_ref, core)
    expected = {name: core[name] for name in (NUMERIC_CONSTRAINTS | LENGTH_CONSTRAINTS) & core.keys()}
    assert {constraint.kind: constraint.value for constraint in type_ref.constraints} == expected, (type_ref, core)
    if type_ref.kind == "optional":
        compare_type(type_ref.arguments[0], core["schema"], definitions)
    elif type_ref.kind == "list":
        compare_type(type_ref.arguments[0], core["items_schema"], definitions)


def compare_schema(schema, reference):
    assert [field.name for field in schema.fields] == list(reference.model_fields)
    assert schema.extra == (reference.model_config.get("extra") or "ignore")
    core = reference.__pydantic_core_schema__
    definitions = {}
    if core["type"] == "definitions":
        definitions = {definition["ref"]: definition for definition in core["definitions"]}
        core = core["schema"]
    for field in schema.fields:
        native, pydantic = field, reference.model_fields[field.name]
        assert native.required == pydantic.is_required(), field
        if native.default:
            assert json.dumps(native.default.value) == json.dumps(pydantic.default), field
        assert native.alias == pydantic.alias, field
        assert native.validation_alias == pydantic.validation_alias, field
        assert native.serialization_alias == pydantic.serialization_alias, field
        assert native.exclude == bool(pydantic.exclude), field
        compare_type(native.type_ref, core["schema"]["fields"][field.name]["schema"], definitions)
    return len(schema.fields)


def compare_reference(external_root):
    import pydantic

    package_name = "_inventory_schema_reference"
    package = types.ModuleType(package_name)
    package.__path__ = [str(INVENTORY)]
    sys.modules[package_name] = package
    inventory = analyze_routes(INVENTORY, "app", "create_app")
    inventory_refs = {
        name: load_reference(INVENTORY / f"{name}.py", f"{package_name}.{name}")
        for name in ("stock", "reservations")
    }
    card = analyze_routes(FIXTURES / "a8a", "main", "create_catalog")
    card_ref = load_reference(FIXTURES / "a8a/models.py", "_card_schema_reference")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        held_out = new_graph(root)
        held_ref = load_reference(root / "models.py", "_held_schema_reference")
        cases = [(schema, getattr(inventory_refs[module], name))
                 for schema in inventory.models
                 for module, name in (schema.symbol.name.split(":"),)]
        cases.extend((schema, getattr(ref, schema.symbol.name.split(":")[-1]))
                     for graph, ref in ((card, card_ref), (held_out, held_ref)) for schema in graph.models)
        if external_root:
            external = analyze_routes(external_root, "main", "app")
            external_ref = load_reference(external_root / "models.py", "_external_schema_reference")
            product, = external.models
            cases.append((product, external_ref.Product))
            assert external.routes[3].parameters[0].type_ref.declaration is product.symbol
        fields = sum(compare_schema(schema, reference) for schema, reference in cases)
        print(f"Pydantic {pydantic.__version__}: {len(cases)} model schemas and {fields} fields match.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ModelSchemaTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    if args.reference:
        compare_reference(args.external)
    return 0


if __name__ == "__main__":
    sys.exit(main())
