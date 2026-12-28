"""Compile a bounded response schema to a typed, ordered JSON projection."""

import ast
from dataclasses import dataclass
import keyword
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).with_name("build-v178-http-a4-headers.py")
HEADERS = runpy.run_path(str(ROOT))
A1 = HEADERS["A1"]
STOCK = runpy.run_path(str(ROOT.with_name("build-v178-http-a3-stock.py")))
MISSING = object()
SCALARS = {"str": str, "int": int, "bool": bool, "float": float}


class MissingResponseField(Exception):
    pass


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1788 unsupported response schema: {detail}")


@dataclass(frozen=True)
class Field:
    input: str
    output: str
    ty: str
    default: object


def valid_name(name):
    return type(name) is str and name.isascii() and name.isidentifier() and not keyword.iskeyword(name) and name != "self"


def read_field(node, schemas):
    require(isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name), "fixed typed fields")
    name = node.target.id
    ty = ast.unparse(node.annotation)
    require(ty in SCALARS or ty in schemas or (ty.endswith(" | None") and ty[:-7] in SCALARS),
            "exact supported result type")
    annotation = node.value
    if not isinstance(annotation, ast.Call):
        return Field(name, name, ty, ast.literal_eval(annotation) if annotation is not None else MISSING)
    require(ast.unparse(annotation.func) == "Field" and len(annotation.args) <= 1, "literal Field")
    keys = [key.arg for key in annotation.keywords]
    require(len(keys) == len(set(keys)) and set(keys) <=
            {"alias", "validation_alias", "serialization_alias", "default_factory"}, "bounded alias or factory")
    attrs = {}
    default = ast.literal_eval(annotation.args[0]) if annotation.args else MISSING
    for key in annotation.keywords:
        if key.arg == "default_factory":
            require(default is MISSING and ty in schemas and ast.unparse(key.value) == ty,
                    "exact nested model defaults")
            default = {}
        else:
            attrs[key.arg] = ast.literal_eval(key.value)
            require(valid_name(attrs[key.arg]), "known identifier alias")
    return Field(attrs.get("validation_alias", attrs.get("alias", name)),
                 attrs.get("serialization_alias", attrs.get("alias", name)), ty, default)


def plan(source):
    tree = ast.parse(source)
    nodes = tree.body[1:] if ast.get_docstring(tree) is not None else tree.body
    first, second, *classes, factory = nodes
    same = A1["same"]
    require(same(first, "from fastapi import FastAPI") and same(second, "from pydantic import BaseModel, Field"),
            "resolved FastAPI and model imports")
    schemas = {}
    for cls in classes:
        require(isinstance(cls, ast.ClassDef) and len(cls.bases) == 1 and ast.unparse(cls.bases[0]) == "BaseModel"
                and not cls.decorator_list and not cls.keywords and cls.name not in schemas, "closed BaseModel")
        fields = [read_field(member, schemas) for member in cls.body]
        require(fields and len({field.output for field in fields}) == len(fields), "distinct public output fields")
        schemas[cls.name] = fields
    require(isinstance(factory, ast.FunctionDef) and factory.name == "create_app"
            and ast.unparse(factory.args) == "" and not factory.decorator_list and len(factory.body) == 4,
            "static app factory")
    start, middleware, endpoint, end = factory.body
    require(same(start, "app = FastAPI()") and same(end, "return app") and same(middleware, """
@app.middleware("http")
async def mark(request, call_next):
    response = await call_next(request)
    response.headers["x-reference-framework"] = "fastapi"
    return response
"""), "observed middleware")
    require(isinstance(endpoint, ast.AsyncFunctionDef) and len(endpoint.decorator_list) == 1
            and ast.unparse(endpoint.args) == "" and len(endpoint.body) == 1
            and isinstance(endpoint.body[0], ast.Return), "literal original endpoint return")
    handler = endpoint.decorator_list[0]
    require(isinstance(handler, ast.Call) and ast.unparse(handler.func) == "app.get"
            and len(handler.args) == 1 and [option.arg for option in handler.keywords] == ["response_model"],
            "static response-model declaration")
    model = ast.unparse(handler.keywords[0].value)
    path = ast.literal_eval(handler.args[0])
    require(model in schemas and type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path), "closed response route")
    result = ast.literal_eval(endpoint.body[0].value)
    return path, schemas, model, result


def lower(schemas, model, result):
    types = {model: f"Projection{index}" for index, model in enumerate(schemas)}

    def convert(ty, value):
        if value is MISSING:
            raise MissingResponseField
        if ty in schemas:
            require(type(value) is dict, "exact nested response object")
            args = [convert(field.ty, value.get(field.input, field.default)) for field in schemas[ty]]
            return f"{types[ty]}({', '.join(args)})"
        if ty.endswith(" | None") and value is None:
            return "None"
        scalar = SCALARS[ty.removesuffix(" | None")]
        require(type(value) is scalar and (scalar is not int or -(2**63) <= value < 2**63),
                "source value matches the declared response type")
        return repr(value)

    declarations = [STOCK["record"](types[name], [(field.output, types.get(field.ty, field.ty)) for field in fields])
                    for name, fields in schemas.items()]
    try:
        expression = convert(model, result)
    except MissingResponseField:
        # A literal result that omits a required field fails response
        # validation before the response starts.
        return "def pyr_raw_response() -> bytes:\n    raise ValueError()\n\npyr_raw_response()\n"
    return "\n\n".join([*declarations, "def pyr_raw_response() -> bytes:\n"
                         f"    return __pyrustc_json_encode({expression})\n\npyr_raw_response()\n"])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    path, schemas, model, result = plan(source.decode())
    headers = [(b"content-type", b"application/json"), (b"x-reference-framework", b"fastapi")]
    HEADERS["build"](args, source, path, headers, lower(schemas, model, result))


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError, KeyError, IndexError, StopIteration) as error:
        raise SystemExit(str(error)) from None
