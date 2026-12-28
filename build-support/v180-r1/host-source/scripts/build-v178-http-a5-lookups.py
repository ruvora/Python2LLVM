"""Compile A7-A lookup and cached dependency calls from the original factory."""

import ast
import keyword
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parent
HEADERS = runpy.run_path(str(ROOT / "build-v178-http-a4-headers.py"))
A2 = runpy.run_path(str(ROOT / "build-v178-http-a2.py"))
RECORD = runpy.run_path(str(ROOT / "build-v178-http-a3-stock.py"))["record"]
A1 = HEADERS["A1"]
same = A1["same"]


def check(ok, detail):
    if not ok:
        raise ValueError(f"E1790 unsupported lookup declaration: {detail}")


def analyze(source):
    HEADERS["CONTEXT"]["plan"](source)
    factory = next(n for n in ast.parse(source).body if isinstance(n, ast.FunctionDef) and n.name == "create_app")

    def resolve(owner, name):
        targets = [(fn, deco) for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef)
                   for deco in fn.decorator_list if isinstance(deco, ast.Call) and ast.unparse(deco.func) == f"{owner}.get"
                   and [ast.unparse(item.value) for item in deco.keywords if item.arg == "operation_id"] == [repr(name)]]
        check(len(targets) == 1, f"registered {name}")
        fn, decorator = targets[0]
        check(len(fn.decorator_list) == len(decorator.args) == len(decorator.keywords) == 1 and fn.returns is None
              and len(fn.body) == 1 and isinstance(fn.body[0], ast.Return), f"closed {name} route")
        return fn, ast.literal_eval(decorator.args[0])

    router, = [node for node in factory.body if isinstance(node, ast.Assign) and len(node.targets) == 1
               and ast.unparse(node.targets[0]) == "router"]
    check(isinstance(router.value, ast.Call) and ast.unparse(router.value.func) == "APIRouter"
          and not router.value.args and [kw.arg for kw in router.value.keywords] == ["prefix"], "static prefix")
    prefix = ast.literal_eval(router.value.keywords[0].value)
    lookup, path = resolve("router", "lookup")
    check(type(path) is str and type(prefix) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+/\{item_id\}", path)
          and re.fullmatch(r"/[A-Za-z0-9/_-]+", prefix), "lookup path parameter")
    args = lookup.args
    check([arg.arg for arg in args.args] == ["item_id", "request", "count"] and len(args.defaults) == 1
          and not args.kwonlyargs and not args.posonlyargs and not args.vararg and not args.kwarg, "lookup arguments")
    default = ast.literal_eval(args.defaults[0])
    matched = re.fullmatch(r"item_id: int, request: Request, count: Annotated\[int, Query\(ge=(-?\d+)\)\]=-?\d+",
                           ast.unparse(args))
    check(matched is not None and type(default) is int, "exact count default and constraint")
    minimum = int(matched[1])
    check(-2**63 <= minimum <= default < 2**63, "bounded count")
    result = lookup.body[0].value
    check(isinstance(result, ast.Dict), "source lookup output")
    supported = {"item_id": ("item_id", "int"), "count": ("count", "int"),
                 "request.cookies.get('session')": ("cookie", "str | None"),
                 "request.headers.get('x-example')": ("header", "str | None")}

    def fields(result, values):
        output = []
        for name, expr in zip(result.keys, result.values):
            name = ast.literal_eval(name)
            key = ast.unparse(expr)
            check(type(name) is str and name.isidentifier() and name != "self" and not keyword.iskeyword(name)
                  and key in values, "exact public return field")
            output.append((name, *values[key]))
        check(output and len({row[0] for row in output}) == len(output), "distinct return fields")
        return output

    projected = fields(result, supported)
    dependency, dep_path = resolve("app", "dependencies")
    check(isinstance(dep_path, str) and re.fullmatch(r"/[A-Za-z0-9/_-]+", dep_path), "literal cache route")
    callbacks = {}
    for argument in dependency.args.args:
        ann = argument.annotation
        check(isinstance(ann, ast.Subscript) and isinstance(ann.slice, ast.Tuple) and len(ann.slice.elts) == 2
              and isinstance(ann.slice.elts[1], ast.Call) and len(ann.slice.elts[1].args) == 1
              and isinstance(ann.slice.elts[1].args[0], ast.Name), "resolved dependency")
        name = ann.slice.elts[1].args[0].id
        if name in callbacks:
            continue
        fn, = [node for node in factory.body if isinstance(node, ast.FunctionDef) and node.name == name]
        check(not fn.decorator_list and fn.returns is None, "original synchronous counter")
        fn.returns = ast.Name(id="int")
        callbacks[name] = A2["parse_callback"](fn)
    dep_args = dependency.args
    check(not dep_args.defaults and not dep_args.kwonlyargs and not dep_args.posonlyargs
          and not dep_args.vararg and not dep_args.kwarg and len(callbacks) == 1, "closed dependency graph")
    check(lookup.name != dependency.name and not any(name.startswith("pyr_") or name.startswith("Lookup")
          for name in [lookup.name, dependency.name, *callbacks]), "unshadowed source call")
    steps = A2["plan_cache"]([A2["parse_lookup"](arg, callbacks) for arg in dep_args.args], callbacks)
    dict_result = dependency.body[0].value
    check(isinstance(dict_result, ast.Dict), "original dependency result")
    dep_fields = fields(dict_result, {arg.arg: (arg.arg, "int") for arg in dep_args.args})
    return (prefix + path.removesuffix("{item_id}"), dep_path, default, minimum, lookup.name,
            dependency.name, projected, dep_fields, callbacks, steps)


def lower(spec):
    _, _, _, _, lookup, dependencies, fields, dep_fields, callbacks, steps = spec
    callback, = callbacks
    inputs = [("item_id", "int"), ("count", "int"), ("cookie", "str | None"), ("header", "str | None")]
    sample = b'{"item_id":1,"count":1,"cookie":null,"header":null}'
    cleaned = [RECORD("LookupInput", inputs), RECORD("LookupReply", [(k, ty) for k, _, ty in fields]),
               RECORD("LookupDependencies", [(k, ty) for k, _, ty in dep_fields]),
               f"def {lookup}({', '.join(f'{k}: {ty}' for k, ty in inputs)}) -> LookupReply:\n"
               f"    return LookupReply({', '.join(value for _, value, _ in fields)})",
               f"def {callback}(value: int) -> int:\n    return value + {callbacks[callback].increment}",
               f"def {dependencies}({', '.join(f'{dep.argument}: int' for dep, _ in steps)}) -> LookupDependencies:\n"
               f"    return LookupDependencies({', '.join(value for _, value, _ in dep_fields)})",
               "def pyr_lookup_run(raw: bytes) -> bytes:\n"
               "    item = __pyrustc_json_decode(LookupInput, raw)\n"
               f"    return __pyrustc_json_encode({lookup}(item.item_id, item.count, item.cookie, item.header))",
               "def pyr_dependencies_run() -> bytes:\n    state = 0"]
    for index, (_, hit) in enumerate(steps):
        if hit is None:
            cleaned[-1] += f"\n    arg_{index} = {callback}(state)\n    state = arg_{index}"
        else:
            cleaned[-1] += f"\n    arg_{index} = arg_{hit}"
    cleaned[-1] += f"\n    return __pyrustc_json_encode({dependencies}({', '.join(f'arg_{i}' for i in range(len(steps)))}))"
    cleaned += [f"pyr_lookup_run({sample!r})\npyr_dependencies_run()"]
    return "\n\n".join(cleaned) + "\n"


def adapt(ir, spec):
    lookup, deps, default, minimum, *_ = spec
    ir, entry = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.M)
    payload = "{ ptr, i64, ptr }"
    result = f"{{ {payload}, i32, i32 }}"
    native_lookup = re.search(rf"^define internal {re.escape(result)} @(pyr_fn_\d+_pyr_lookup_run)\("
                              rf"{re.escape(payload)} %\w+\)", ir, re.M)
    native_deps = re.search(rf"^define internal {re.escape(result)} @(pyr_fn_\d+_pyr_dependencies_run)\(\)", ir, re.M)
    check(entry == 1 and native_lookup and native_deps, "native lookup ABI")
    definitions = []
    for name, path in (("lookup", lookup), ("dependencies", deps)):
        encoded = path.encode("ascii")
        literal = "".join(f"\\{byte:02X}" for byte in encoded)
        definitions.extend([f'@.pyr_{name}_path = private constant [{len(encoded)} x i8] c"{literal}"',
                            f"@pyr_{name}_path = constant {{ ptr, i64 }} {{ ptr @.pyr_{name}_path, i64 {len(encoded)} }}"])
    definitions += [f"@pyr_lookup_default = constant i64 {default}", f"@pyr_lookup_minimum = constant i64 {minimum}", f"""
define i32 @pyr_dependencies_eval(ptr %out) {{
  %call = call {result} @{native_deps[1]}()
  %body = extractvalue {result} %call, 0
  store {payload} %body, ptr %out, align 8
  %status = extractvalue {result} %call, 1
  ret i32 %status
}}

define i32 @pyr_lookup_eval(ptr %data, i64 %length, ptr %out) {{
  %view = insertvalue {payload} zeroinitializer, ptr %data, 0
  %input = insertvalue {payload} %view, i64 %length, 1
  %call = call {result} @{native_lookup[1]}({payload} %input)
  %body = extractvalue {result} %call, 0
  store {payload} %body, ptr %out, align 8
  %status = extractvalue {result} %call, 1
  ret i32 %status
}}
"""]
    return "\n".join([ir, *definitions])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    spec = analyze(source.decode())
    HEADERS["build"](args, source, None, None, lower(spec), adapter=lambda ir, _path, _headers: adapt(ir, spec))


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError, StopIteration) as error:
        raise SystemExit(str(error)) from None
