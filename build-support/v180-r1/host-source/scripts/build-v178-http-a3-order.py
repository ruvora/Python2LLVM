"""Compile the verified A7-A order route and its original return expression."""

import ast
from hashlib import sha256
import json
import keyword
from pathlib import Path
import re
import runpy


SCRIPTS = Path(__file__).resolve().parent
A1 = runpy.run_path(str(SCRIPTS / "build-v178-http-a1.py"))
STOCK = runpy.run_path(str(SCRIPTS / "build-v178-http-a3-stock.py"))
CONTEXT = runpy.run_path(str(SCRIPTS / "build-v178-http-a3-context.py"))
same, run = A1["same"], A1["run"]


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1785 unsupported order declaration: {detail}")


def analyze(source):
    CONTEXT["plan"](source)
    nodes = ast.parse(source).body
    classes = {node.name: node for node in nodes if isinstance(node, ast.ClassDef)}
    schemas = {
        "Details": """class Details(BaseModel):
    model_config = ConfigDict(extra="forbid")
    labels: list[str] = Field(default_factory=list)
    note: str | None = None
""",
        "Item": """class Item(BaseModel):
    model_config = ConfigDict(extra="forbid", populate_by_name=True)
    name: str = Field(min_length=1, validation_alias="title")
    price: Decimal = Field(ge=0)
    quantity: int = Field(default=1, ge=1)
    details: Details = Field(default_factory=Details)

    @field_validator("name")
    @classmethod
    def strip_name(cls, value: str) -> str:
        value = value.strip()
        if not value:
            raise ValueError("name cannot be blank")
        return value
""",
        "PublicItem": """class PublicItem(BaseModel):
    name: str
    price: Decimal
    quantity: int
    labels: list[str]

    @field_serializer("price")
    def format_price(self, value: Decimal) -> str:
        return format(value, ".2f")
""",
    }
    require(all(name in classes and same(classes[name], schema) for name, schema in schemas.items()),
            "input model, validator and response serializer")
    projection = [(node.target.id, {"Decimal": 1, "list[int]": 0, "list[str]": 2}.get(ast.unparse(node.annotation), 0))
                  for node in classes["PublicItem"].body if isinstance(node, ast.AnnAssign)]
    factory = next(node for node in nodes if isinstance(node, ast.FunctionDef) and node.name == "create_app")
    require(any(same(node, 'app = FastAPI(title="pyrustc original FastAPI reference", version="1.0.0", lifespan=lifespan)')
                for node in factory.body) and any(same(node, "app.include_router(router)") for node in factory.body),
            "registered router with no application or router dependency override")
    router, = [node for node in factory.body if isinstance(node, ast.Assign) and len(node.targets) == 1
               and ast.unparse(node.targets[0]) == "router"]
    require(isinstance(router.value, ast.Call) and not router.value.args and ast.unparse(router.value.func) == "APIRouter"
            and [arg.arg for arg in router.value.keywords] == ["prefix"], "static router prefix")
    prefix = ast.literal_eval(router.value.keywords[0].value)
    matches = [(node, decorator) for node in factory.body if isinstance(node, ast.AsyncFunctionDef)
               for decorator in node.decorator_list if isinstance(decorator, ast.Call)
               and ast.unparse(decorator.func) == "router.post"
               and {kw.arg: ast.unparse(kw.value) for kw in decorator.keywords}
               == {"response_model": "PublicItem", "operation_id": "'create_item'"}]
    require(len(matches) == 1, "unique source order endpoint")
    endpoint, decorator = matches[0]
    require(len(endpoint.decorator_list) == 1 and len(decorator.args) == 1 and len(decorator.keywords) == 2 and
            ast.unparse(endpoint.args) == "item_id: int, item: Item, q: str | None=None" and
            endpoint.returns is None and len(endpoint.body) == 1 and isinstance(endpoint.body[0], ast.Return),
            "ordered endpoint arguments and return")
    path = ast.literal_eval(decorator.args[0])
    require(type(prefix) is str and type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", prefix)
            and re.fullmatch(r"/[A-Za-z0-9/_-]+/\{item_id\}", path), "static order path with one path argument")
    returned = endpoint.body[0].value
    require(isinstance(returned, ast.Dict) and endpoint.name.isascii() and
            endpoint.name not in {"OrderArgs", "OrderResult", "Item", "Details", "OrderLabel", "pyr_order_call"},
            "direct native order function")
    shape = {"name": "str", "price": "str", "quantity": "int", "labels": "list[OrderLabel]",
             "private_secret": "str", "item_id": "int", "q": "str | None"}
    keys = [ast.literal_eval(key) for key in returned.keys]
    require(len(keys) == len(shape) and set(keys) == shape.keys()
            and all(key.isidentifier() and not keyword.iskeyword(key) for key in keys), "complete exact result fields")
    safe = (ast.Constant, ast.Name, ast.Attribute, ast.Load, ast.BinOp, ast.Add, ast.Sub)
    require(all(isinstance(node, safe) for value in returned.values for node in ast.walk(value)),
            "bounded native return expressions")
    projected = ", ".join(ast.unparse(value) for value in returned.values)
    result_fields = [(field, shape[field]) for field in keys]
    return prefix + path.removesuffix("{item_id}"), endpoint.name, result_fields, projected, projection


def lower(name, fields, projected, projection):
    record = STOCK["record"]
    shape = dict(fields)
    require(fields == [("name", "str"), ("price", "str"), ("quantity", "int"),
                       ("labels", "list[OrderLabel]"), ("private_secret", "str"), ("item_id", "int"), ("q", "str | None")]
            and projection == [("name", 0), ("price", 1), ("quantity", 0), ("labels", 2)],
            "native order result prefix and public serializer")
    public = [(field, shape[field]) for field, _ in projection]
    public_values = ", ".join(f"result.{field}" for field, _ in projection)
    sample = b'{"item_id":7,"item":{"name":"test","price":"1","quantity":1,"details":{"labels":[],"note":null}},"q":null}'
    return "\n\n".join([
        record("OrderLabel", [("value", "str")]),
        record("Details", [("labels", "list[OrderLabel]"), ("note", "str | None")]),
        record("Item", [("name", "str"), ("price", "str"), ("quantity", "int"), ("details", "Details")]),
        record("OrderArgs", [("item_id", "int"), ("item", "Item"), ("q", "str | None")]),
        record("OrderResult", fields),
        record("OrderPublic", public),
        f"def {name}(item_id: int, item: Item, q: str | None) -> OrderResult:\n    return OrderResult({projected})",
        f"""def pyr_order_compute(bound: OrderArgs) -> OrderResult:
    return {name}(bound.item_id, bound.item, bound.q)

def pyr_order_render(result: OrderResult) -> bytes:
    return __pyrustc_json_encode(OrderPublic({public_values}))

def pyr_order_reply(bound: OrderArgs) -> bytes:
    return pyr_order_render(pyr_order_compute(bound))

def pyr_order_call(body: bytes) -> bytes:
    return pyr_order_reply(__pyrustc_json_decode(OrderArgs, body))

pyr_order_call({sample!r})
""",
    ])


def adapt(ir, path, projection):
    ir, entry = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    payload = "{ ptr, i64, ptr }"
    result = f"{{ {payload}, i32, i32 }}"
    function = re.search(rf"^define internal {re.escape(result)} @(pyr_fn_\d+_pyr_order_call)\("
                         rf"{re.escape(payload)} %\w+\)", ir, re.MULTILINE)
    require(entry == 1 and function is not None, "verified bytes call ABI")
    reply = re.search(rf"^define internal {re.escape(result)} @(pyr_fn_\d+_pyr_order_reply)\(ptr %\w+\)",
                      ir, re.MULTILINE)
    require(reply is not None and re.search(r"^define internal void @pyr_native_record_fields_list_0_1_0\(ptr", ir, re.M),
            "typed order reply and verified label release ABI")
    compute = re.search(r"^define internal \{ ptr, i32, i32 \} @(pyr_fn_\d+_pyr_order_compute)\(ptr %\w+\)",
                        ir, re.MULTILINE)
    render = re.search(rf"^define internal {re.escape(result)} @(pyr_fn_\d+_pyr_order_render)\(ptr %\w+\)",
                       ir, re.MULTILINE)
    layout = "{ { ptr, i64, i64, i64, ptr }, { ptr, i64, i64, i64, ptr }, i64, ptr, { ptr, i64, i64, i64, ptr }, i64, { i8, { ptr, i64, i64, i64, ptr } } }"
    drop = [fn[1] for fn in re.finditer(r"^define internal void @(pyr_native_record_fields_release_\d+)\(ptr %0\) \{\n(.*?)^\}",
                                      ir, re.MULTILINE | re.DOTALL) if f"getelementptr inbounds {layout}, ptr %0" in fn[2]]
    require(compute and render and len(drop) == 1, "checked generated order result ownership and projection")
    encoded = path.encode("ascii")
    literal = "".join(f"\\{byte:02X}" for byte in encoded)
    field_type = "{ { ptr, i64 }, i32 }"
    field_globals = []
    rows = []
    for index, (name, kind) in enumerate(projection):
        symbol = f"@.pyr_order_field_{index}"
        literal_name = "".join(f"\\{byte:02X}" for byte in name.encode("ascii"))
        field_globals.append(f'{symbol} = private constant [{len(name)} x i8] c"{literal_name}"')
        rows.append(f"{field_type} {{ {{ ptr, i64 }} {{ ptr {symbol}, i64 {len(name)} }}, i32 {kind} }}")
    return ir + "\n" + "\n".join(field_globals) + f"""
@.pyr_order_path = private constant [{len(encoded)} x i8] c"{literal}"
@pyr_order_path = constant {{ ptr, i64 }} {{ ptr @.pyr_order_path, i64 {len(encoded)} }}
@pyr_order_projection = constant [{len(rows)} x {field_type}] [{', '.join(rows)}]
@pyr_order_projection_count = constant i64 {len(rows)}

@pyr_order_drop_bound_labels = alias void (ptr), ptr @pyr_native_record_fields_list_0_1_0

define i32 @pyr_order_emit_bound(ptr %bound, ptr %out) {{
  %result = call {result} @{reply[1]}(ptr %bound)
  %value = extractvalue {result} %result, 0
  store {payload} %value, ptr %out, align 8
  %fault = extractvalue {result} %result, 1
  ret i32 %fault
}}

@pyr_order_drop_result = alias void (ptr), ptr @{drop[0]}

define i32 @pyr_order_compute_bound(ptr %bound, ptr %out) {{
  %result = call {{ ptr, i32, i32 }} @{compute[1]}(ptr %bound)
  %obj = extractvalue {{ ptr, i32, i32 }} %result, 0
  store ptr %obj, ptr %out, align 8
  %fault = extractvalue {{ ptr, i32, i32 }} %result, 1
  ret i32 %fault
}}

define i32 @pyr_order_render_bound(ptr %record, ptr %out) {{
  %result = call {result} @{render[1]}(ptr %record)
  %value = extractvalue {result} %result, 0
  store {payload} %value, ptr %out, align 8
  %fault = extractvalue {result} %result, 1
  ret i32 %fault
}}

define i32 @pyr_order_eval(ptr %data, i64 %length, ptr %out) {{
  %view = insertvalue {payload} zeroinitializer, ptr %data, 0
  %body = insertvalue {payload} %view, i64 %length, 1
  %result = call {result} @{function[1]}({payload} %body)
  %value = extractvalue {result} %result, 0
  store {payload} %value, ptr %out, align 8
  %fault = extractvalue {result} %result, 1
  ret i32 %fault
}}
"""


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    path, name, fields, projected, projection = analyze(source.decode())
    args.out.mkdir(parents=True, exist_ok=False)
    (args.out / "verified-leaf.py").write_text(lower(name, fields, projected, projection), encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", "verified-leaf.py", "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    code = adapt((args.out / "leaf.ll").read_text(), path, projection)
    if args.sanitize_host:
        code = re.sub(r"^(define .+) \{$", r"\1 sanitize_address {", code, flags=re.MULTILINE)
    ir.write_text(code, encoding="utf-8", newline="\n")
    run("opt-19", "-passes=verify", "-disable-output", ir)
    flags = []
    if args.sanitize_host:
        instrumented = args.out / "app-asan.ll"
        run("opt-19", "-passes=asan", "-S", ir, "-o", instrumented)
        ir = instrumented
        flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"]
    obj = args.out / "app-http.o"
    run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj)
    run("cc", *flags, obj, *sorted(args.out.glob("leaf.*.o")), args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    report = {"source": sha256(source).hexdigest(), "endpoint": name, "path_prefix": path, "dependencies": [],
              "compiler": sha256(args.compiler.read_bytes()).hexdigest(), "host": sha256(args.host.read_bytes()).hexdigest(),
              "elf": sha256((args.out / "app").read_bytes()).hexdigest()}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError, IndexError, StopIteration) as error:
        raise SystemExit(str(error)) from None
