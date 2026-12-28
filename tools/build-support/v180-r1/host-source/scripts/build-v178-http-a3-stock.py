"""Lower the statically bound A7-B endpoints to native calls behind HTTP ABI v1."""

import ast
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parents[1]
A1 = runpy.run_path(str(ROOT / "scripts/build-v178-http-a1.py"))
A2 = runpy.run_path(str(ROOT / "scripts/build-v178-http-a2.py"))
same, run, json_body = (A1[key] for key in ("same", "run", "json_body"))


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1783 unsupported A7-B declaration: {detail}")


def record(name, fields):
    formals = ", ".join(f"{key}: {ty}" for key, ty in fields)
    return "\n".join([f"class {name}:", *(f"    {key}: {ty}" for key, ty in fields),
                      f"    def __init__(self, {formals}) -> None:",
                      *(f"        self.{key} = {key}" for key, _ in fields), ""])


def module_route(source, imports, models, method):
    tree = ast.parse(source)
    prefix = [ast.unparse(node) for node in tree.body[:len(imports)]]
    require(prefix == imports, "module imports and callback resolution")
    body = tree.body[len(imports):]
    require(len(body) == 2 + len(models) + (method == "get") and same(body[0], "router = APIRouter()"),
            "router and declarations")
    require(all(same(node, expected) for node, expected in zip(body[1:], models)), "input and output schema")
    *helper, route = body[1 + len(models):]
    route_kind = ast.FunctionDef if method == "get" else ast.AsyncFunctionDef
    require(isinstance(route, route_kind) and len(route.decorator_list) == 1 and route.returns is None,
            "sync GET and async POST")
    decorator = route.decorator_list[0]
    require(isinstance(decorator, ast.Call) and ast.unparse(decorator.func) == f"router.{method}" and
            len(decorator.args) == 1, "static route")
    pattern = re.escape("/{sku}") if method == "get" else ""
    path = ast.literal_eval(decorator.args[0])
    require(type(path) is str and re.fullmatch(r"/[a-zA-Z0-9/_-]+" + pattern, path), "route path")
    keywords = {arg.arg: ast.unparse(arg.value) for arg in decorator.keywords}
    expected = {"response_model": "StockSnapshot"} if method == "get" else {
        "response_model": "ReservationPublic", "status_code": "201"}
    require(keywords == expected and len(keywords) == len(decorator.keywords), "response registration")
    return path, route, helper


def parameters(function):
    args = function.args
    require(not args.posonlyargs and not args.kwonlyargs and not args.defaults and
            not args.vararg and not args.kwarg and not getattr(function, "type_params", ()), "exact call signature")
    return args.args


def signature(args):
    return ", ".join(ast.unparse(arg) for arg in args)


def exception(node, expected_fault):
    require(isinstance(node, ast.Raise) and node.cause is None and isinstance(node.exc, ast.Call) and
            ast.unparse(node.exc.func) == "HTTPException" and not node.exc.args and
            [item.arg for item in node.exc.keywords] == ["status_code", "detail"], "HTTP exception edge")
    status, detail = [ast.literal_eval(item.value) for item in node.exc.keywords]
    require(type(status) is int and 400 <= status < 500 and status != 405 and type(detail) is str,
            "exception status and payload")
    return ast.parse(f"raise {expected_fault}()").body[0], (status, json_body({"detail": detail}))


def result(function, name, types):
    original = function.body[-1]
    require(isinstance(original, ast.Return) and isinstance(original.value, ast.Dict), "record result")
    keys = [ast.literal_eval(key) for key in original.value.keys]
    require(keys == [field for field, _ in types], "return field evaluation order")
    values = list(original.value.values)
    safe = (ast.Name, ast.Load, ast.Attribute, ast.Constant, ast.List, ast.BinOp,
            ast.UnaryOp, ast.Add, ast.Sub, ast.Mult, ast.USub)
    require(all(isinstance(node, safe) for value in values for node in ast.walk(value)),
            "bounded nonblocking response expressions")
    if name == "ReservationResult":
        visits = values[3]
        require(isinstance(visits, ast.List) and len(visits.elts) == 3, "bounded request visits")
        values[3] = ast.List(elts=[ast.Call(func=ast.Name(id="VisitValue"), args=[expr], keywords=[])
                                 for expr in visits.elts])
    function.body[-1] = ast.Return(value=ast.Call(func=ast.Name(id=name), args=values, keywords=[]))
    function.returns = ast.Name(id=name)


def load(sources):
    factory = ast.parse(sources["app.py"]).body
    require(len(factory) == 4 and [ast.unparse(node) for node in factory[:3]] == [
        "from fastapi import FastAPI", "from .reservations import router as reservation_router",
        "from .stock import router as stock_router"], "app imports")
    fn = factory[3]
    require(isinstance(fn, ast.FunctionDef) and fn.name == "create_app" and not fn.decorator_list and
            not parameters(fn) and ast.unparse(fn.returns) == "FastAPI" and len(fn.body) == 5 and
            all(same(node, source) for node, source in zip(fn.body[:1] + fn.body[2:], [
                "app = FastAPI()", "app.include_router(stock_router)", "app.include_router(reservation_router)",
                "return app"])), "inventory setup and router order")
    init = fn.body[1]
    require(isinstance(init, ast.Assign) and len(init.targets) == 1 and
            ast.unparse(init.targets[0]) == "app.state.inventory" and isinstance(init.value, ast.Dict),
            "literal inventory")
    initial = ast.literal_eval(init.value)
    require(isinstance(initial, dict) and bool(initial) and len(initial) == len(init.value.keys) and all(
        type(k) is str and bool(k) and type(v) is int and 0 <= v < 2**63
        for k, v in initial.items()), "exact initial stock values")

    declared = ast.parse(sources["dependencies.py"]).body
    require(len(declared) == 2 and same(declared[0], "from fastapi import Request"), "dependency module")
    callback = declared[1]
    require(isinstance(callback, ast.AsyncFunctionDef) and not callback.decorator_list and
            signature(parameters(callback)) == "request: Request" and ast.unparse(callback.returns) == "int" and
            len(callback.body) == 3 and same(callback.body[2], "return count"), "request-local dependency")
    update, store = callback.body[:2]
    require(isinstance(update, ast.Assign) and isinstance(update.value, ast.BinOp) and
            same(store, "request.state.visits = count"), "dependency state binding")
    step = ast.literal_eval(update.value.right)
    require(type(step) is int and 0 <= step < 2**62 and
            same(update, f"count = getattr(request.state, 'visits', 0) + {step}"), "bounded dependency update")
    callbacks = {callback.name: A2["Callback"]("visits", step)}

    common = ["from typing import Annotated", "from fastapi import APIRouter, Depends, HTTPException, Request"]
    stock_path, stock, [snapshot] = module_route(sources["stock.py"], [
        *common, "from pydantic import BaseModel", "from .dependencies import " + callback.name],
        ["class StockSnapshot(BaseModel):\n    sku: str\n    available: int"], "get")
    post_path, reserve, _ = module_route(sources["reservations.py"], [
        *common, "from pydantic import BaseModel, ConfigDict, Field", "from .dependencies import " + callback.name], [
        'class ReservationInput(BaseModel):\n    model_config = ConfigDict(extra="forbid")\n'
        '    sku: str = Field(min_length=1)\n    units: int = Field(ge=1)',
        'class ReservationPublic(BaseModel):\n    sku: str\n    reserved: int\n    remaining: int\n    visits: list[int]',
    ], "post")
    names = [callback.name, snapshot.name, stock.name, reserve.name]
    require(len(set(names)) == 4 and all(name.isascii() and not name.startswith(("_", "pyr_a3_")) and name not in
            {"StockSnapshot", "ReservationInput", "Inventory", "VisitValue", "StockResult", "ReservationResult",
             "IndexError", "ValueError", "str", "int", "list"} for name in names), "unshadowed native function names")

    stock_args, reserve_args = parameters(stock), parameters(reserve)
    require(len(stock_args) == 4 and len(reserve_args) == 5 and
            ast.unparse(stock_args[0]) == f"snapshot: Annotated[StockSnapshot, Depends({snapshot.name})]" and
            signature(reserve_args[:2]) == "payload: ReservationInput, request: Request",
            "typed request and resolved snapshot dependency")
    require(isinstance(snapshot, ast.AsyncFunctionDef) and not snapshot.decorator_list and
            signature(parameters(snapshot)) == "sku: str, request: Request" and
            ast.unparse(snapshot.returns) == "StockSnapshot", "suspension-free snapshot signature")

    read, guard, output = snapshot.body
    require(same(read, "available = request.app.state.inventory.get(sku)") and isinstance(guard, ast.If)
            and ast.unparse(guard.test) == "available is None" and len(guard.body) == 1 and not guard.orelse
            and same(output, "return StockSnapshot(sku=sku, available=available)"), "snapshot read effect")
    missing, lookup_failure = exception(guard.body[0], "IndexError")
    snapshot.args.args[-1].annotation = ast.Name(id="Inventory")
    snapshot.body = [ast.parse("if sku not in request.values: pass").body[0],
                     ast.parse("return StockSnapshot(sku, request.values[sku])").body[0]]
    snapshot.body[0].body = [missing]

    setup, lookup, check, update, change, output = reserve.body
    require(same(setup, "inventory = request.app.state.inventory") and
            same(lookup, "available = inventory.get(payload.sku)") and
            isinstance(check, ast.If) and ast.unparse(check.test) == "available is None or payload.units > available" and
            len(check.body) == 1 and not check.orelse and isinstance(update, ast.Assign) and
            len(update.targets) == 1 and ast.unparse(update.targets[0]) == "remaining" and
            same(change, "inventory[payload.sku] = remaining"), "single-executor stock transaction")
    require(all(isinstance(node, (ast.BinOp, ast.UnaryOp, ast.Name, ast.Load, ast.Attribute, ast.Constant,
                                  ast.Add, ast.Sub, ast.Mult, ast.USub)) for node in ast.walk(update.value)),
            "bounded arithmetic in original stock update")
    conflict, reserve_failure = exception(check.body[0], "ValueError")
    reserve.args.args[1].annotation = ast.Name(id="Inventory")
    miss = ast.parse("if payload.sku not in inventory: pass").body[0]
    miss.body = [deepcopy(conflict)]
    check.test = ast.parse("payload.units > available", mode="eval").body
    check.body = [conflict]
    reserve.body = [ast.parse("inventory = request.values").body[0], miss,
                    ast.parse("available = inventory[payload.sku]").body[0], check, update, change, output]

    stock_fields = [("sku", "str"), ("available", "int"), ("internal_visits", "list[VisitValue]")]
    reserve_fields = [("sku", "str"), ("reserved", "int"), ("remaining", "int"),
                      ("visits", "list[VisitValue]"), ("internal_previous_stock", "int")]
    require(len(stock.body) == 1, "bounded read-only synchronous endpoint")
    stock_result = stock.body[-1]
    require(isinstance(stock_result, ast.Return) and isinstance(stock_result.value, ast.Dict), "stock result fields")
    internal_visits = stock_result.value.values[-1]
    require(isinstance(internal_visits, ast.List) and len(internal_visits.elts) == 3, "stock visits")
    result(stock, "StockResult", stock_fields)
    internal_visits.elts = [ast.Call(func=ast.Name(id="VisitValue"), args=[value], keywords=[])
                            for value in internal_visits.elts]
    result(reserve, "ReservationResult", reserve_fields)
    lookups = []
    for endpoint, offset in ((stock, 1), (reserve, 2)):
        args = endpoint.args.args
        steps = A2["plan_cache"]([A2["parse_lookup"](arg, callbacks) for arg in args[offset:]], callbacks)
        for arg in args[offset:]:
            arg.annotation = ast.Name(id="int")
        lookups.append(steps)
        endpoint.decorator_list = []
    stock.args.args[0].annotation = ast.Name(id="StockSnapshot")
    return (stock_path.removesuffix("{sku}"), post_path, initial, step, snapshot, stock, reserve, lookups,
            stock_fields, reserve_fields, lookup_failure, reserve_failure, callback.name)


def lower(plan):
    _, _, initial, step, snapshot, stock, reserve, lookups, stock_fields, reserve_fields, _, _, callback = plan
    modules = [record("Inventory", [("values", "dict[str, int]")]),
               record("ReservationInput", [("sku", "str"), ("units", "int")]),
               record("StockSnapshot", [("sku", "str"), ("available", "int")]), record("VisitValue", [("value", "int")]),
               record("StockResult", stock_fields), record("ReservationResult", reserve_fields),
               f"def {callback}(visits: int) -> int:\n    return visits + {step}",
               f"def pyr_a3_inventory() -> Inventory:\n    return Inventory({initial!r})"]
    for fn in (snapshot, stock, reserve):
        # This subset admits async functions only where the body has no await.
        function = ast.FunctionDef(name=fn.name, args=fn.args, body=fn.body, decorator_list=[],
                                   returns=fn.returns, type_comment=None)
        modules.append(ast.unparse(ast.fix_missing_locations(function)))
    for read_only, steps in zip((True, False), lookups):
        name = "query" if read_only else "reserve"
        lines = [f"def pyr_a3_{name}(inventory: Inventory, body: bytes) -> bytes:",
                 "    payload = __pyrustc_json_decode(ReservationInput, body)"]
        actuals = []
        if read_only:
            lines.append(f"    item = {snapshot.name}(payload.sku, inventory)")
            actuals.append("item")
        else:
            actuals += ["payload", "inventory"]
        lines.append("    visits = 0")
        for index, (_, hit) in enumerate(steps):
            value = f"arg_{index}"
            lines.append(f"    {value} = {callback}(visits)" if hit is None else f"    {value} = arg_{hit}")
            if hit is None:
                lines.append(f"    visits = {value}")
            actuals.append(value)
        endpoint = stock.name if read_only else reserve.name
        lines.append(f"    return __pyrustc_json_encode({endpoint}({', '.join(actuals)}))")
        modules.append("\n".join(lines))
    sample = json_body({"sku": next(iter(initial)), "units": 1})
    modules.append(f"inventory = pyr_a3_inventory()\npyr_a3_query(inventory, {sample!r})\npyr_a3_reserve(inventory, {sample!r})")
    return "\n\n".join(modules) + "\n"


def link_ir(ir, plan):
    stock_path, post_path, *_, lookup_failure, reserve_failure, _ = plan
    ir, entry_count = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    require(entry_count == 1, "generated module entry")
    names = dict(re.findall(r"^define internal [^@\n]+ @(pyr_fn_\d+_pyr_a3_(inventory|query|reserve))\(",
                            ir, re.MULTILINE))
    names = {kind: symbol for symbol, kind in names.items()}
    require(names.keys() == {"inventory", "query", "reserve"} and
            "define internal void @pyr_native_record_fields_release_0(ptr " in ir, "native route entry points")
    bytes_type = "{ ptr, i64, ptr }"
    outcome = f"{{ {bytes_type}, i32, i32 }}"
    key = "{ ptr, i64, i64, i64, ptr }"
    definitions = []
    for name, value in (("stock_path", stock_path.encode()), ("post_path", post_path.encode()),
                        ("query_error", lookup_failure[1]), ("reserve_error", reserve_failure[1])):
        literal = "".join(f"\\{byte:02X}" for byte in value)
        definitions += [f'@.pyr_a3_{name} = private constant [{len(value)} x i8] c"{literal}"',
                        f"@pyr_a3_{name} = constant {{ ptr, i64 }} {{ ptr @.pyr_a3_{name}, i64 {len(value)} }}"]
    definitions += [f"@pyr_a3_query_status = constant i16 {lookup_failure[0]}",
                    f"@pyr_a3_reserve_status = constant i16 {reserve_failure[0]}",
                    f"""
define ptr @pyr_a3_open() {{
  %outcome = call {{ ptr, i32, i32 }} @{names['inventory']}()
  %owner = extractvalue {{ ptr, i32, i32 }} %outcome, 0
  %fault = extractvalue {{ ptr, i32, i32 }} %outcome, 1
  %success = icmp eq i32 %fault, 0
  %result = select i1 %success, ptr %owner, ptr null
  ret ptr %result
}}

define void @pyr_a3_close(ptr %inventory) {{
  call void @pyr_native_record_fields_release_0(ptr %inventory)
  ret void
}}
"""]
    for name in ("query", "reserve"):
        symbol = names[name]
        require(re.search(rf"^define internal {re.escape(outcome)} @{symbol}\(ptr %\w+, "
                          rf"{re.escape(bytes_type)} %\w+, ptr %\w+\)", ir, re.MULTILINE), "checked call ABI")
        definitions.append(f"""
define i32 @pyr_a3_{name}(ptr %inventory, ptr %data, i64 %len, ptr %out) {{
  %key = alloca {key}, align 8
  store {key} zeroinitializer, ptr %key, align 8
  %input = insertvalue {bytes_type} zeroinitializer, ptr %data, 0
  %body = insertvalue {bytes_type} %input, i64 %len, 1
  %value = call {outcome} @{symbol}(ptr %inventory, {bytes_type} %body, ptr %key)
  %payload = extractvalue {outcome} %value, 0
  store {bytes_type} %payload, ptr %out, align 8
  %fault = extractvalue {outcome} %value, 1
  %key_owner = getelementptr {key}, ptr %key, i32 0, i32 4
  %key_kind = getelementptr {key}, ptr %key, i32 0, i32 2
  %owner = load ptr, ptr %key_owner, align 8
  %kind = load i64, ptr %key_kind, align 8
  %string_error = icmp eq i32 %fault, 14
  %owned = icmp sge i64 %kind, 0
  %release = and i1 %string_error, %owned
  %to_drop = select i1 %release, ptr %owner, ptr null
  call void @pyr_native_drop_string_owner_if_present(ptr %to_drop)
  ret i32 %fault
}}
""")
    require(re.search(r"^define .*@pyr_native_drop_string_owner_if_present\(ptr", ir, re.MULTILINE),
            "checked string key cleanup ABI")
    return "\n".join([ir, *definitions])


def main():
    args = A1["build_arguments"](__doc__)
    sources = {name: args.source.with_name(name).read_text(encoding="utf-8")
               for name in ("app.py", "stock.py", "reservations.py", "dependencies.py")}
    require(args.source.name == "app.py", "application module")
    plan = load(sources)
    lowered = lower(plan)
    args.out.mkdir(parents=True, exist_ok=False)
    (args.out / "verified-leaf.py").write_text(lowered, encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", "verified-leaf.py", "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    code = link_ir((args.out / "leaf.ll").read_text(), plan)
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
    link_flags = ["-Wl,--gc-sections", *flags]
    run("cc", *link_flags, obj, *sorted(args.out.glob("leaf.*.o")), args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    manifest = {"sources": {name: sha256(args.source.with_name(name).read_bytes()).hexdigest() for name in sources},
                "compiler": sha256(args.compiler.read_bytes()).hexdigest(), "host": sha256(args.host.read_bytes()).hexdigest(),
                "link_flags": link_flags,
                "elf": sha256((args.out / "app").read_bytes()).hexdigest()}
    (args.out / "build.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError) as error:
        raise SystemExit(str(error)) from None
