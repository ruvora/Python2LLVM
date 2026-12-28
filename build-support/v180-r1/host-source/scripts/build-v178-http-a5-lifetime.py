"""Lower the A7-A scoped dependencies and lifespan into native request entries."""

import ast
import keyword
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parent
HEADERS = runpy.run_path(str(ROOT / "build-v178-http-a4-headers.py"))
LOOKUPS = runpy.run_path(str(ROOT / "build-v178-http-a5-lookups.py"))
A1 = HEADERS["A1"]
same = A1["same"]
RECORD = LOOKUPS["RECORD"]


def check(condition, detail):
    if not condition:
        raise ValueError(f"E1791 unsupported lifetime declaration: {detail}")


def parse_event(node):
    value = ast.literal_eval(node.value.args[0])
    check(type(value) is str and value.isprintable() and same(node, f"state['events'].append({value!r})"),
          "literal lifecycle effect")
    return value


def analyze(source):
    HEADERS["CONTEXT"]["plan"](source)
    factory, = [node for node in ast.parse(source).body if isinstance(node, ast.FunctionDef) and node.name == "create_app"]
    local = {fn.name: fn for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef)}
    app_assignment, = [stmt for stmt in factory.body if isinstance(stmt, ast.Assign) and
                       len(stmt.targets) == 1 and ast.unparse(stmt.targets[0]) == "app"]
    check(isinstance(app_assignment.value, ast.Call) and ast.unparse(app_assignment.value.func) == "FastAPI",
          "original app factory")
    life_kw, = [kw for kw in app_assignment.value.keywords if kw.arg == "lifespan"]
    life = local[ast.unparse(life_kw.value)]
    start, stop = [parse_event(life.body[i]) for i in (1, 3)]
    check(same(life, f"""@asynccontextmanager
async def {life.name}(app: FastAPI):
    state['startup'] += 1
    state['events'].append({start!r})
    yield
    state['events'].append({stop!r})
    state['shutdown'] += 1
"""), "app startup and shutdown")
    state, = [stmt for stmt in factory.body if isinstance(stmt, ast.Assign) and
              len(stmt.targets) == 1 and ast.unparse(stmt.targets[0]) == "state"]
    initial = ast.literal_eval(state.value)["resource_startup"]
    check(type(initial) is int and 0 <= initial < 2**63 - 1, "initial resource generation")

    def route(operation):
        matches = [(fn, deco) for fn in local.values() for deco in fn.decorator_list if isinstance(deco, ast.Call)
                   and ast.unparse(deco.func) == "app.get" and len(deco.args) == len(deco.keywords) == 1
                   and deco.keywords[0].arg == "operation_id" and isinstance(deco.keywords[0].value, ast.Constant)
                   and deco.keywords[0].value.value == operation]
        fn, deco = matches[0] if len(matches) == 1 else (None, None)
        check(fn is not None and fn.decorator_list == [deco] and fn.returns is None, f"{operation} GET route")
        path = ast.literal_eval(deco.args[0])
        check(type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path), "static lifetime route")
        return fn, path

    endpoint, path = route("lifetime")
    error, error_path = route("lifetime_error")
    args = ast.unparse(endpoint.args)
    matched = re.fullmatch(
        r"(\w+): Annotated\[str, Depends\((\w+)\)\], (\w+): Annotated\[str, Depends\((\w+), scope='function'\)\], "
        r"(\w+): Annotated\[dict, Depends\((\w+), scope='lifespan'\)\]", args)
    check(matched is not None, "request, function and lifespan dependency order")
    request_arg, request_name, function_arg, function_name, shared_arg, shared_name = matched.groups()

    def dependency(name):
        fn = local[name]
        enter = parse_event(fn.body[0])
        guard = fn.body[1]
        value = ast.literal_eval(guard.body[0].value.value)
        leave = parse_event(guard.finalbody[0])
        check(type(value) is str and same(fn, f"""async def {name}():
    state['events'].append({enter!r})
    try:
        yield {value!r}
    finally:
        state['events'].append({leave!r})
"""), "scope acquisition and guaranteed cleanup")
        return value, enter, leave

    request, request_enter, request_exit = dependency(request_name)
    function, function_enter, function_exit = dependency(function_name)
    shared = local[shared_name]
    resource_start, resource_stop = [parse_event(shared.body[i]) for i in (1, 3)]
    result = shared.body[2].value.value
    field = ast.literal_eval(result.keys[0])
    check(type(field) is str and field.isidentifier() and not keyword.iskeyword(field) and
          same(shared, f"""async def {shared_name}():
    state['resource_startup'] += 1
    state['events'].append({resource_start!r})
    yield {{{field!r}: state['resource_startup']}}
    state['events'].append({resource_stop!r})
    state['resource_shutdown'] += 1
"""), "shared lifetime resource")
    handler = parse_event(endpoint.body[0])
    check(len(endpoint.body) == 2 and same(endpoint.body[1],
          f"return {{'request': {request_arg}, 'function': {function_arg}, **{shared_arg}}}") and
          field not in {"request", "function"}, "endpoint returns dependencies in declared order")
    check(re.fullmatch(rf"\w+: Annotated\[str, Depends\({request_name}\)\]", ast.unparse(error.args)) is not None
          and len(error.body) == 1 and isinstance(error.body[0], ast.Raise), "error endpoint dependency")
    raised = error.body[0].exc
    status, detail = (ast.literal_eval(kw.value) for kw in raised.keywords)
    check(type(status) is int and 400 <= status <= 599 and type(detail) is str and
          same(error.body[0], f"raise HTTPException(status_code={status}, detail={detail!r})"),
          "source HTTP exception")
    return (path, error_path, status, detail, initial, field, start, stop, resource_start, resource_stop,
            request, function, request_enter, request_exit, function_enter, function_exit, handler)


def lower(spec):
    _, _, _, _, initial, field, start, stop, resource_start, resource_stop, request, function, request_enter, \
        request_exit, function_enter, function_exit, handler = spec
    return RECORD("LifetimeReply", [("request", "str"), ("function", "str"), (field, "int")]) + f"""

def life_event(trace: bool, event: str) -> int:
    if trace:
        print(event)
    return 0

def life_open(trace: bool) -> int:
    life_event(trace, {resource_start!r})
    life_event(trace, {start!r})
    return {initial} + 1

def life_stop(trace: bool) -> int:
    life_event(trace, {stop!r})
    life_event(trace, {resource_stop!r})
    return 0

def life_release(trace: bool) -> int:
    life_event(trace, {request_exit!r})
    return 0

def life_error(trace: bool) -> int:
    life_event(trace, {request_enter!r})
    try:
        raise ValueError()
    finally:
        life_release(trace)

def life_enter(trace: bool) -> int:
    life_event(trace, {request_enter!r})
    life_event(trace, {function_enter!r})
    return 0

def life_function_exit(trace: bool) -> int:
    life_event(trace, {function_exit!r})
    return 0

def life_prepare(generation: int, trace: bool) -> bytes:
    life_event(trace, {handler!r})
    response = LifetimeReply({request!r}, {function!r}, generation)
    return __pyrustc_json_encode(response)

generation = life_open(False)
life_enter(False)
life_prepare(generation, False)
life_function_exit(False)
life_release(False)
life_stop(False)
life_error(False)
"""


def adapt(ir, spec):
    path, error_path, status, detail, *_ = spec
    ir, count = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.M)
    check(count == 1, "standalone sample entry")
    payload = "{ ptr, i64, ptr }"
    returned = f"{{ {payload}, i32, i32 }}"
    definitions = [f"@pyr_life_error_status = constant i16 {status}"]
    for name, data in (("path", path.encode()), ("error_path", error_path.encode()),
                       ("error_body", A1["json_body"]({"detail": detail}))):
        escaped = "".join(f"\\{byte:02X}" for byte in data)
        definitions += [f'@.pyr_life_{name} = private constant [{len(data)} x i8] c"{escaped}"',
                        f"@pyr_life_{name} = constant {{ ptr, i64 }} {{ ptr @.pyr_life_{name}, i64 {len(data)} }}"]
    scalar_functions = ("open", "stop", "release", "error", "enter", "function_exit")
    for name in (*scalar_functions, "prepare"):
        result = returned if name == "prepare" else "{ i64, i32, i32 }"
        found = re.search(rf"^define internal ([^\n@]+) @(pyr_fn_\d+_life_{name})\(", ir, re.M)
        check(found is not None and found[1].strip() == result, f"{name} verified call ABI")
        param = "i64 %generation, " if name == "prepare" else ""
        store = payload if name == "prepare" else "i64"
        definitions.append(f"""
define i32 @pyr_life_{name}({param}i8 %trace, ptr %out) {{
  %enabled = icmp ne i8 %trace, 0
  %result = call {result} @{found[2]}({param}i1 %enabled)
  %value = extractvalue {result} %result, 0
  store {store} %value, ptr %out, align 8
  %status = extractvalue {result} %result, 1
  ret i32 %status
}}
""")
    return "\n".join([ir, *definitions])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    spec = analyze(source.decode())
    HEADERS["build"](args, source, None, None, lower(spec), adapter=lambda ir, *_: adapt(ir, spec))


if __name__ == "__main__":
    try:
        main()
    except (AttributeError, IndexError, KeyError, SyntaxError, TypeError, ValueError) as error:
        raise SystemExit(str(error)) from None
