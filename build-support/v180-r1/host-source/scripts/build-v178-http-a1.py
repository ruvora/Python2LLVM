"""Lower the bounded a1 FastAPI surface to the verified native leaf and HTTP ABI v1."""
import argparse
import ast
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def require(condition, reason):
    if not condition:
        raise ValueError(f"E1781 Unsupported a1 FastAPI declaration: {reason}")


def same(node, source):
    return ast.dump(node) == ast.dump(ast.parse(source).body[0])


def header(value):
    return isinstance(value, str) and re.fullmatch(r"[a-z0-9][a-z0-9-]*", value) is not None


def function_parameters(function, names):
    args = function.args
    require([arg.arg for arg in args.args] == names and not args.posonlyargs and not args.kwonlyargs
            and not args.vararg and not args.kwarg and not args.defaults and not getattr(function, "type_params", ())
            and function.returns is None, f"parameters and return annotation of {function.name}")


@dataclass(frozen=True)
class Route:
    path: str
    condition: str | None
    denied: tuple[int, bytes] | None
    success: bytes


def parse_route(function, variable):
    function_parameters(function, [])
    decorator, = function.decorator_list
    require(isinstance(decorator, ast.Call) and ast.unparse(decorator.func) == "app.get"
            and len(decorator.args) == 1 and not decorator.keywords, f"GET declaration on {function.name}")
    path = ast.literal_eval(decorator.args[0])
    require(isinstance(path, str) and re.fullmatch(r"/[A-Za-z0-9/_-]+", path) is not None, "static path")
    condition = denied = None
    body = function.body
    if len(body) == 2 and isinstance(body[0], ast.If):
        guard = body[0]
        require(not guard.orelse and len(guard.body) == 1 and isinstance(guard.body[0], ast.Raise), "conditional raise")
        test = guard.test
        require(isinstance(test, ast.Compare) and len(test.ops) == 1 and isinstance(test.ops[0], ast.Eq)
                and ast.unparse(test.left) == f"{variable}.get()", "request context condition")
        condition = ast.literal_eval(test.comparators[0])
        require(isinstance(condition, str) and condition.isascii(), "ASCII context value")
        raised = guard.body[0]
        error = raised.exc
        require(raised.cause is None and isinstance(error, ast.Call) and ast.unparse(error.func) == "HTTPException"
                and not error.args and [item.arg for item in error.keywords] == ["status_code", "detail"], "HTTP exception")
        status, detail = (ast.literal_eval(item.value) for item in error.keywords)
        require(type(status) is int and 400 <= status <= 499 and status != 405 and isinstance(detail, str), "HTTP exception payload")
        denied = status, json_body({"detail": detail})
        body = body[1:]
    require(len(body) == 1 and isinstance(body[0], ast.Return), f"return of {function.name}")
    value = ast.literal_eval(body[0].value)
    require(isinstance(value, dict) and all(isinstance(k, str) and type(v) in (str, int, bool, type(None))
                                           for k, v in value.items()), f"flat JSON result of {function.name}")
    return Route(path, condition, denied, json_body(value))


def analyze(source):
    imports_a, imports_b, context, factory = ast.parse(source).body
    require(same(imports_a, "from contextvars import ContextVar") and
            same(imports_b, "from fastapi import FastAPI, HTTPException, Request"), "imports")
    require(isinstance(context, ast.Assign) and len(context.targets) == 1 and
            isinstance(context.targets[0], ast.Name) and isinstance(context.value, ast.Call) and
            ast.unparse(context.value.func) == "ContextVar" and len(context.value.args) == 1 and
            isinstance(ast.literal_eval(context.value.args[0]), str) and
            [item.arg for item in context.value.keywords] == ["default"], "one ContextVar declaration")
    variable = context.targets[0].id
    require(variable not in {"FastAPI", "HTTPException", "Request", "ContextVar", "app", "create_app"},
            "context declaration shadows a framework binding")
    default = ast.literal_eval(context.value.keywords[0].value)
    require(isinstance(default, str) and default.isascii(), "ASCII context default")
    require(isinstance(factory, ast.FunctionDef) and factory.name == "create_app" and not factory.decorator_list, "application factory")
    function_parameters(factory, [])
    opening, middleware, *routes, closing = factory.body
    require(bool(routes) and same(opening, "app = FastAPI()") and same(closing, "return app"), "static route registration")
    require(isinstance(middleware, ast.AsyncFunctionDef) and len(middleware.decorator_list) == 1
            and ast.unparse(middleware.decorator_list[0]) == "app.middleware('http')", "single HTTP middleware")
    function_parameters(middleware, ["request", "call_next"])
    require(isinstance(middleware.args.args[0].annotation, ast.Name)
            and middleware.args.args[0].annotation.id == "Request" and middleware.args.args[1].annotation is None,
            "middleware parameter annotations")
    setup, guarded = middleware.body
    require(isinstance(setup, ast.Assign) and isinstance(setup.value, ast.Call) and len(setup.value.args) == 1,
            "context setup")
    lookup = setup.value.args[0]
    require(isinstance(lookup, ast.Call) and len(lookup.args) == 2, "request header lookup")
    name = ast.literal_eval(lookup.args[0])
    require(header(name) and same(setup, f"token = {variable}.set(request.headers.get({name!r}, ''))"), "middleware context source")
    require(isinstance(guarded, ast.Try) and not guarded.handlers and not guarded.orelse and
            len(guarded.body) == 3, "middleware try/finally")
    call, update, result = guarded.body
    require(isinstance(update, ast.Assign) and len(update.targets) == 1 and
            isinstance(update.targets[0], ast.Subscript), "response header assignment")
    response_header = ast.literal_eval(update.targets[0].slice)
    response_value = ast.literal_eval(update.value)
    require(header(response_header) and response_header not in ("content-type", "content-length", "transfer-encoding", "allow")
            and isinstance(response_value, str) and response_value.isascii() and response_value.isprintable()
            and same(call, "response = await call_next(request)")
            and same(update, f"response.headers[{response_header!r}] = {response_value!r}")
            and same(result, "return response") and len(guarded.finalbody) == 1
            and same(guarded.finalbody[0], f"{variable}.reset(token)"), "middleware effects and cleanup")
    require(all(isinstance(route, ast.AsyncFunctionDef) and len(route.decorator_list) == 1 for route in routes),
            "static async route definitions")
    routes = [parse_route(route, variable) for route in routes]
    require(len({route.path for route in routes}) == len(routes), "duplicate static path")
    return routes, (name, response_header, response_value, default)


def json_body(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def owned_literal(value):
    midpoint = len(value) // 2
    return f"{value[:midpoint]!r} + {value[midpoint:]!r}"


def native_source(routes):
    status = ["def http_a1_status(route: int, predicate: bool) -> int:"]
    body = ["def http_a1_body(route: int, predicate: bool) -> bytes:"]
    for index, route in enumerate(routes):
        branch = f"    if route == {index}:"
        status.append(branch)
        body.append(branch)
        if route.denied:
            code, payload = route.denied
            status.extend(("        if predicate:", f"            return {code}"))
            body.extend(("        if predicate:", f"            return {owned_literal(payload)}"))
        status.append("        return 200")
        body.append(f"        return {owned_literal(route.success)}")
    status.extend((f"    if route == {len(routes)}:", "        return 404", "    return 405"))
    body.extend((f"    if route == {len(routes)}:", f"        return {owned_literal(json_body({'detail': 'Not Found'}))}",
                 f"    return {owned_literal(json_body({'detail': 'Method Not Allowed'}))}"))
    return "\n".join([*status, "", *body, "", "http_a1_status(0, False)", "http_a1_body(0, False)", ""])


def link_ir(ir, routes, spans):
    functions = re.findall(r"^define internal ([^@\n]+) @(pyr_fn_\d+_http_a1_(?:body|status))\(", ir, re.MULTILINE)
    types = {name.rsplit("_", 1)[1]: (result.strip(), name) for result, name in functions}
    require(set(types) == {"body", "status"} and types["status"][0] == "i64", "verified leaf signatures")
    original_body_type, body_name = types["body"]
    body_type = "{ ptr, i64, ptr }"
    require(original_body_type == "{ { ptr, i64, ptr }, i32, i32 }", "owned bytes and checked failure ABI")
    require(len(re.findall(r"^define i32 @main\(", ir, re.MULTILINE)) == 1, "native module entry symbol")
    ir = re.sub(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    data = []
    span_type = "{ ptr, i64 }"

    def llvm_span(value):
        if value is None:
            return f"{span_type} zeroinitializer"
        encoded = value.encode("ascii")
        symbol = f"@pyr_a1_data_{len(data)}"
        literal = "".join(f"\\{byte:02X}" for byte in encoded + b"\x00")
        data.append(f'{symbol} = private constant [{len(encoded) + 1} x i8] c"{literal}"')
        return f"{span_type} {{ ptr {symbol}, i64 {len(encoded)} }}"

    span_globals = [f"@pyr_a1_{name} = constant {llvm_span(value)}" for name, value in
                    zip(("request_header", "response_header", "response_value", "context_default"), spans)]
    route_type = f"{{ {span_type}, {span_type} }}"
    rows = [f"{route_type} {{ {llvm_span(route.path)}, {llvm_span(route.condition)} }}" for route in routes]
    memcmp = "" if re.search(r"^declare .*@memcmp\(", ir, re.MULTILINE) else "declare i32 @memcmp(ptr, ptr, i64)"
    adapter = f"""
{memcmp}
define i32 @pyr_a1_evaluate(i64 %route, ptr %context, ptr %context_value, ptr %guard,
                           ptr %predicate_out, ptr %status, ptr %body, ptr %middleware_header) {{
entry:
  %saved = load {span_type}, ptr %context, align 8
  %header = load {span_type}, ptr %context_value, align 8
  store {span_type} %header, ptr %context, align 8
  %want = load {span_type}, ptr %guard, align 8
  %wanted_data = extractvalue {span_type} %want, 0
  %wanted_size = extractvalue {span_type} %want, 1
  %actual_data = extractvalue {span_type} %header, 0
  %actual_size = extractvalue {span_type} %header, 1
  %has_condition = icmp ne ptr %wanted_data, null
  %same_size = icmp eq i64 %actual_size, %wanted_size
  %comparable = and i1 %has_condition, %same_size
  br i1 %comparable, label %check_empty, label %skip
check_empty:
  %empty = icmp eq i64 %wanted_size, 0
  br i1 %empty, label %evaluate, label %compare
compare:
  %order = call i32 @memcmp(ptr %wanted_data, ptr %actual_data, i64 %wanted_size)
  %matches = icmp eq i32 %order, 0
  br label %evaluate
skip:
  br label %evaluate
evaluate:
  %predicate = phi i1 [ %matches, %compare ], [ true, %check_empty ], [ false, %skip ]
  %trace = zext i1 %predicate to i32
  store i32 %trace, ptr %predicate_out, align 4
  %value = call {original_body_type} @{body_name}(i64 %route, i1 %predicate)
  %fault = extractvalue {original_body_type} %value, 1
  %ok = icmp eq i32 %fault, 0
  br i1 %ok, label %success, label %failure
success:
  %bytes = extractvalue {original_body_type} %value, 0
  store {body_type} %bytes, ptr %body, align 8
  %code = call i64 @{types['status'][1]}(i64 %route, i1 %predicate)
  store i64 %code, ptr %status, align 8
  %key = load {span_type}, ptr @pyr_a1_response_header, align 8
  %value_span = load {span_type}, ptr @pyr_a1_response_value, align 8
  %header_value = getelementptr {{ {span_type}, {span_type} }}, ptr %middleware_header, i32 0, i32 1
  store {span_type} %key, ptr %middleware_header, align 8
  store {span_type} %value_span, ptr %header_value, align 8
  store {span_type} %saved, ptr %context, align 8
  ret i32 0
failure:
  store {span_type} %saved, ptr %context, align 8
  ret i32 -3
}}
"""
    return "\n".join([ir, *data, *span_globals, f"@pyr_a1_route_count = constant i64 {len(rows)}",
                      f"@pyr_a1_routes = constant [{len(rows)} x {route_type}] [{', '.join(rows)}]", adapter])


def run(*argv, cwd=None):
    subprocess.run(argv, cwd=cwd, check=True)


def build_arguments(description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("source", type=Path)
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--sanitize-host", action="store_true")
    parser.add_argument("--llvm-opt", choices=(0, 2), type=int, default=2)
    return parser.parse_args()


def build(args, source, routes, spans, lowered, *, relative_leaf_path=False):
    args.out.mkdir(parents=True, exist_ok=False)
    normalized = args.out / "verified-leaf.py"
    normalized.write_text(lowered, encoding="utf-8", newline="\n")
    leaf = args.out / "leaf"
    if relative_leaf_path:
        run(args.compiler.resolve(), "build", normalized.name, "-O0", "-o", leaf.name, cwd=args.out)
    else:
        run(args.compiler, "build", normalized, "-O0", "-o", leaf)
    ir = args.out / "app.ll"
    ir.write_text(link_ir(leaf.with_suffix(".ll").read_text(), routes, spans), encoding="utf-8", newline="\n")
    obj = args.out / "app-http.o"
    run("opt-19", "-passes=verify", "-disable-output", ir)
    run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj)
    sanitizer = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"] if args.sanitize_host else []
    support = sorted(args.out.glob("leaf.*.o"))
    run("cc", *sanitizer, obj, *support, args.host, "-ldl", "-lpthread", "-lm",
        "-o", args.out / "app")
    report = {"source_sha256": sha256(source).hexdigest(), "routes": [route.path for route in routes],
              "compiler_sha256": sha256(args.compiler.read_bytes()).hexdigest(),
              "host_sha256": sha256(args.host.read_bytes()).hexdigest(),
              "elf_sha256": sha256((args.out / "app").read_bytes()).hexdigest(),
              "app_rust_sources": 0, "app_cargo_rustc_invocations": 0}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


def main():
    args = build_arguments(__doc__)
    source = args.source.read_bytes()
    routes, spans = analyze(source.decode("utf-8"))
    build(args, source, routes, spans, native_source(routes))


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError) as error:
        raise SystemExit(str(error)) from None
